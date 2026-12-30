//! Native processes owned by one conversation runtime.
//!
//! Every `execute` launch is supervised by a monitor thread until completion or
//! stop; callers only wait up to `wait_ms`. Each call returns a unified
//! observation with bounded 8 KiB per-stream previews advancing per-process
//! cursors, while saved output remains readable through `output:` references.
//! An [`Observer`] reads lifecycle notices and active counts without touching
//! model cursors.

#[cfg(test)]
use super::OUTPUT_LIMIT;
use super::required_string;
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::process::Started;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod entry;
mod lifecycle;
mod observer;
mod root;
pub use lifecycle::{Completion, RootNotice};
use observer::Window;
#[cfg(test)]
use observer::read_window;
pub use observer::{Notice, Observer, Process};

const STOP_WAIT: Duration = Duration::from_secs(10);
/// Default initial wait for `execute` when `wait_ms` is omitted.
pub(super) const DEFAULT_WAIT: Duration = Duration::from_secs(10);
/// Per-stream preview budget in bytes for each `execute`, `poll` or `stop` call.
pub(super) const PREVIEW_LIMIT: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct Registry {
    // Replaced when the conversation ends, so observers never see a later one.
    scope: Mutex<Arc<Scope>>,
    #[cfg(test)]
    default_wait: Mutex<Option<Duration>>,
}

#[derive(Default)]
struct Scope {
    entries: Mutex<Vec<Arc<Entry>>>,
    /// Numbers terminal transitions no call reported.
    sequence: AtomicUsize,
    /// Wakes a local interface on lifecycle changes.
    listener: Mutex<Option<lifecycle::Listener>>,
}

pub(super) struct Stream {
    pub reference: String,
    pub path: PathBuf,
}

struct Entry {
    id: String,
    command: String,
    streams: [Stream; 2],
    stop: Cancellation,
    state: Mutex<State>,
    changed: Condvar,
    monitor: Mutex<Option<JoinHandle<()>>>,
    started: Instant,
    scope: Weak<Scope>,
    /// The root's exit, observed while the boundary stays open.
    watch: crate::process::Watch,
}

#[derive(Default)]
struct State {
    outcome: Option<Outcome>,
    cursors: [u64; 2],
    finished: Option<Instant>,
    /// Calls that will report this process's state when they stop waiting.
    waiters: usize,
    /// Set when no call reported the terminal transition; orders completions.
    sequence: Option<usize>,
    /// The model has seen the terminal transition.
    reported: bool,
    /// The root process exited while supervised descendants keep running.
    root: Option<crate::process::RootExit>,
    /// When this runtime learned of that exit.
    root_seen: Option<Instant>,
    /// One settled root exit, distinct from the final tree completion.
    root_notice: Option<(usize, crate::process::RootExit)>,
    /// A tool result or accepted request already told the model about the root.
    root_reported: bool,
}

/// How one process ended, once its final output is available.
#[derive(Clone)]
pub(super) struct Outcome {
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    /// The root's earlier exit when descendants outlived it.
    pub root: Option<crate::process::RootExit>,
}

/// Why a call stopped waiting for a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitEnd {
    /// The process finished or the wait elapsed.
    Elapsed,
    /// The root process exited while descendants keep the tree open.
    RootExited,
    /// `cancellation` interrupted the wait.
    Cancelled,
}

impl Registry {
    fn scope(&self) -> Arc<Scope> {
        Arc::clone(&self.scope.lock().unwrap())
    }

    pub(super) fn default_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some(wait) = *self.default_wait.lock().unwrap() {
            return wait;
        }
        DEFAULT_WAIT
    }

    #[cfg(test)]
    pub(super) fn set_default_wait(&self, wait: Duration) {
        *self.default_wait.lock().unwrap() = Some(wait);
    }

    /// Adopts a launched process, waits up to `wait`, and returns a unified
    /// observation. Interrupting a default foreground wait stops the process.
    pub(super) fn adopt(
        &self,
        command: &str,
        streams: [Stream; 2],
        started: Started,
        wait: Duration,
        foreground: bool,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        let scope = self.scope();
        let entry = Arc::new(Entry {
            id: format!("process-{}", crate::storage::identifier()),
            command: command.into(),
            streams,
            stop: Cancellation::default(),
            state: Mutex::new(State {
                waiters: 1,
                ..State::default()
            }),
            changed: Condvar::new(),
            monitor: Mutex::new(None),
            started: Instant::now(),
            scope: Arc::downgrade(&scope),
            watch: started.watch(),
        });
        let observed = Arc::downgrade(&entry);
        entry.watch.on_change(move || {
            if let Some(entry) = observed.upgrade()
                && entry.observe_root()
            {
                let observed = Arc::downgrade(&entry);
                thread::spawn(move || {
                    thread::sleep(entry::ROOT_SETTLE);
                    if let Some(entry) = observed.upgrade() {
                        entry.settle_root();
                    }
                });
            }
        });
        // Register before waiting so an interrupted wait leaves a discoverable handle.
        scope.adopt(Arc::clone(&entry));
        let owner = Arc::clone(&entry);
        let monitor = thread::spawn(move || {
            let result = started.supervise(None, &owner.stop);
            let mut outcome = Outcome::from(result);
            outcome.root = owner.watch.root();
            owner.transition(|state| {
                state.outcome = Some(outcome);
                state.finished = Some(Instant::now());
            });
            owner.changed.notify_all();
            owner.notify();
        });
        *entry.monitor.lock().unwrap() = Some(monitor);
        let end = entry.wait_held(wait, cancellation, false);
        if foreground && end == WaitEnd::Cancelled {
            entry.stop.cancel();
            entry.wait_held(STOP_WAIT, &Cancellation::default(), true);
        }
        entry.observe(if foreground { WaitEnd::Elapsed } else { end })
    }

    pub(super) fn execute(
        &self,
        arguments: &Value,
        cancellation: &Cancellation,
        redactor: &crate::redact::Redactor,
    ) -> Result<Value, String> {
        let action = required_string(arguments, "action")?;
        if action == "list" {
            return Ok(self.list(redactor));
        }
        if !matches!(action, "poll" | "stop") {
            return Err("action must be list, poll or stop".into());
        }
        let id = required_string(arguments, "process_id")?;
        let wait = if action == "stop" {
            STOP_WAIT
        } else {
            wait_argument(arguments)?.unwrap_or(Duration::ZERO)
        };
        let entry = self
            .scope()
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "No process {id} belongs to this conversation runtime. Processes end when Jecode exits or the conversation changes and are never restarted; their saved output references remain readable. Use action list for current processes."
                )
            })?;
        if action == "stop" {
            entry.request_stop();
        }
        // A poll ends early when the root exits during it; a stop waits for the tree.
        let end = entry.wait(wait, cancellation, action == "stop");
        entry.observe(end)
    }

    fn list(&self, redactor: &crate::redact::Redactor) -> Value {
        let scope = self.scope();
        let entries = scope.entries.lock().unwrap();
        Value::object([(
            "processes",
            Value::Array(
                entries
                    .iter()
                    .map(|entry| {
                        let mut state = entry.state.lock().unwrap();
                        state.reported |= state.outcome.is_some();
                        let mut fields = entry.status(&state);
                        state.root_reported |= state.root.is_some();
                        fields.insert(
                            "command".into(),
                            Value::string(lifecycle::bounded_command(&entry.command, redactor)),
                        );
                        fields.insert(
                            "elapsed_seconds".into(),
                            Value::number(entry.elapsed(&state).as_secs()),
                        );
                        fields.insert(
                            "stdout_reference".into(),
                            Value::string(&entry.streams[0].reference),
                        );
                        fields.insert(
                            "stderr_reference".into(),
                            Value::string(&entry.streams[1].reference),
                        );
                        Value::Object(fields)
                    })
                    .collect(),
            ),
        )])
    }

    /// Stops every owned process and forgets them; used when the conversation ends.
    pub(super) fn stop_all(&self) {
        let scope = std::mem::take(&mut *self.scope.lock().unwrap());
        let entries = std::mem::take(&mut *scope.entries.lock().unwrap());
        for entry in &entries {
            entry.stop.cancel();
        }
        for entry in &entries {
            if let Some(monitor) = entry.monitor.lock().unwrap().take() {
                let _ = monitor.join();
            }
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.stop_all();
    }
}

pub(super) fn wait_argument(arguments: &Value) -> Result<Option<Duration>, String> {
    arguments
        .get("wait_ms")
        .map(|value| {
            value
                .as_usize()
                .map(|milliseconds| Duration::from_millis(milliseconds as u64))
                .ok_or_else(|| "wait_ms must be a nonnegative integer".to_string())
        })
        .transpose()
}

/// Complete UTF-8 prefix length, leaving any trailing incomplete multibyte
/// sequence for a later read while the stream is still growing.
pub(super) fn complete_prefix(bytes: &[u8]) -> usize {
    let mut index = 0;
    while index < bytes.len() {
        match std::str::from_utf8(&bytes[index..]) {
            Ok(_) => return bytes.len(),
            Err(error) => {
                index += error.valid_up_to();
                match error.error_len() {
                    Some(invalid) => index += invalid,
                    None => return index,
                }
            }
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests;
