//! Command processes owned by one conversation runtime.
//!
//! Every Bash and exec launch is one of these. A monitor thread owns the
//! supervised boundary until completion, the execution timeout or a stop; the
//! launching call only waits for it. Results read the saved, credential-masked
//! streams from per-process cursors, so every byte is either returned or
//! identified for `read`. An [`Observer`] reads the same streams without
//! touching those cursors.

#[cfg(test)]
use super::OUTPUT_LIMIT;
use super::{legacy, required_string};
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
mod monitor;
mod observer;
mod paging;
mod root;
pub use lifecycle::{Completion, RootNotice};
#[cfg(test)]
use observer::read_window;
pub use observer::{Notice, Observer, Page, Process, Window};
#[cfg(test)]
use paging::read_after;
use paging::{OutputMode, complete_prefix};

const STOP_WAIT: Duration = Duration::from_secs(10);
/// How long a launch without `wait_ms` holds the call before yielding.
pub(super) const DEFAULT_WAIT: Duration = Duration::from_secs(10);
pub(super) const DEFAULT_OUTPUT_LIMIT: usize = 16 * 1024;
pub(super) const MAX_OUTPUT_LIMIT: usize = 256 * 1024;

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
    /// Wakes a local interface on lifecycle changes and opted-in updates.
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
    #[cfg(all(test, unix))]
    capture_probe: Option<crate::process::CaptureProbe>,
    terminal: Option<Arc<crate::pty::Control>>,
    started: Instant,
    scope: Weak<Scope>,
    /// The root's exit, observed while the boundary stays open.
    watch: crate::process::Watch,
}

#[derive(Default)]
struct State {
    updates: Option<monitor::Updates>,
    outcome: Option<Outcome>,
    cursors: [u64; 2],
    finished: Option<Instant>,
    /// Calls that will report this process's state when they stop waiting.
    /// While there are any, a completion needs no announcement.
    waiters: usize,
    /// Advances when the user moves the current waits into the background.
    released: usize,
    /// The launching call has returned without a final result.
    returned: bool,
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
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    /// False when supervision itself failed and no output counts exist.
    pub supervised: bool,
    /// The root's earlier exit when its descendants outlived it.
    pub root: Option<crate::process::RootExit>,
}

/// Controls the initial wait and the lifetime of one launched process.
pub(super) struct Adoption<'a> {
    pub updates: Option<monitor::Updates>,
    pub timeout: Option<Duration>,
    pub wait: Duration,
    /// The caller left the wait to Jecode: the wait keeps the turn's
    /// cancellation ownership and a finished command returns its final result.
    pub foreground: bool,
    pub output_limit: usize,
    pub cancellation: &'a Cancellation,
}

/// What a launching call returns.
pub(super) enum Launched {
    /// A foreground command ended within its wait.
    Finished(Outcome),
    Report(Result<Value, String>),
}

/// Why a call stopped waiting for a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitEnd {
    /// The process finished or the wait elapsed.
    Elapsed,
    /// The root process exited while its descendants keep the process open.
    RootExited,
    /// `cancellation` interrupted the wait.
    Cancelled,
    /// The user moved this wait into the background.
    Released,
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

    /// Adopts a launched process, then waits up to `wait` for completion.
    pub(super) fn adopt(
        &self,
        command: &str,
        streams: [Stream; 2],
        started: Started,
        adoption: Adoption<'_>,
    ) -> Launched {
        self.adopt_control(command, streams, started, adoption, None)
    }

    pub(super) fn adopt_terminal(
        &self,
        command: &str,
        streams: [Stream; 2],
        started: Started,
        adoption: Adoption<'_>,
        terminal: Arc<crate::pty::Control>,
    ) -> Result<Value, String> {
        match self.adopt_control(command, streams, started, adoption, Some(terminal)) {
            Launched::Report(report) => report,
            Launched::Finished(_) => unreachable!("only a foreground wait returns a final result"),
        }
    }

    fn adopt_control(
        &self,
        command: &str,
        streams: [Stream; 2],
        started: Started,
        adoption: Adoption<'_>,
        terminal: Option<Arc<crate::pty::Control>>,
    ) -> Launched {
        let Adoption {
            updates,
            timeout,
            wait,
            foreground,
            output_limit,
            cancellation,
        } = adoption;
        let scope = self.scope();
        #[cfg(all(test, unix))]
        let capture_probe = started.capture_probe();
        let entry = Arc::new(Entry {
            id: format!("process-{}", crate::sessions::identifier()),
            command: command.into(),
            streams,
            stop: Cancellation::default(),
            // The launching call reports whatever happens from here on.
            state: Mutex::new(State {
                updates,
                waiters: 1,
                ..State::default()
            }),
            changed: Condvar::new(),
            monitor: Mutex::new(None),
            #[cfg(all(test, unix))]
            capture_probe: Some(capture_probe),
            terminal,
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
        // Register before waiting so an interrupted wait leaves a discoverable process.
        scope.adopt(Arc::clone(&entry));
        let owner = Arc::clone(&entry);
        let monitor = thread::spawn(move || {
            let result = started.supervise(timeout, &owner.stop, &mut |_| Ok(()));
            if let Some(terminal) = &owner.terminal {
                terminal.close();
            }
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
        // The launching waiter was registered with the entry at generation 0,
        // before the root could have been seen to exit.
        let end = entry.wait_held(wait, cancellation, Some(0), false);
        if !foreground {
            return Launched::Report(entry.report(end, output_limit, OutputMode::Next));
        }
        if end == WaitEnd::Cancelled {
            // Interrupting a foreground wait ends the command it was waiting for.
            entry.stop.cancel();
            entry.wait_held(STOP_WAIT, &Cancellation::default(), None, true);
        }
        if let Some(outcome) = entry.final_outcome() {
            return Launched::Finished(outcome);
        }
        let mut report = entry.report(end, output_limit, OutputMode::Next);
        // A process ending just now is a result, in the form of a process report.
        if let Ok(Value::Object(fields)) = &mut report
            && matches!(
                fields.get("status").and_then(Value::as_str),
                Some("running" | "stopping")
            )
        {
            fields.insert("yielded".into(), Value::Bool(true));
        }
        Launched::Report(report)
    }

    pub(super) fn execute(
        &self,
        arguments: &Value,
        cancellation: &Cancellation,
        redactor: &crate::redact::Redactor,
    ) -> Result<Value, String> {
        let action = required_string(arguments, "action")?;
        if action != "watch" && arguments.get("notify").is_some() {
            return Err("Only process watch accepts notify".into());
        }
        if action == "list" {
            return Ok(self.list(redactor));
        }
        if !matches!(
            action,
            "poll" | "stop" | "write" | "resize" | "interrupt" | "watch" | "unwatch"
        ) {
            return Err(
                "action must be list, poll, stop, write, resize, interrupt, watch or unwatch"
                    .into(),
            );
        }
        let id = required_string(arguments, "process_id")?;
        let output_limit = output_limit(arguments)?;
        let output_mode = OutputMode::parse(arguments)?;
        // Checked before acting: a rejected call must not have delivered input.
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
        if matches!(action, "watch" | "unwatch") {
            if cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            // Configuration is not a poll. Leave both cursors and undelivered
            // lifecycle events untouched, even when output is already available.
            let enabled = entry.change_alerts(|updates| {
                if action == "watch" {
                    updates.watch(arguments.get("notify").ok_or("watch requires notify")?)?;
                } else {
                    updates.unwatch();
                }
                Ok(updates.enabled())
            })?;
            return Ok(Value::object([
                ("process_id", Value::string(id)),
                ("alerts", enabled.map_or(Value::Null, Value::Bool)),
            ]));
        }
        if matches!(action, "write" | "resize" | "interrupt") {
            if entry.state.lock().unwrap().outcome.is_some() || entry.stop.requested() {
                return Err("The process has ended or is stopping".into());
            }
            let terminal = entry
                .terminal
                .as_ref()
                .ok_or("This process has no interactive terminal")?;
            match action {
                "write" => {
                    let bytes = match (arguments.get("text"), arguments.get("key")) {
                        (Some(Value::String(text)), None) => text.as_bytes(),
                        (None, Some(Value::String(key))) => crate::pty::key(key)?,
                        _ => return Err("write needs either text or key".into()),
                    };
                    if arguments.get("key").and_then(Value::as_str) == Some("Ctrl+C") {
                        terminal.interrupt(cancellation)?;
                    } else {
                        terminal.write(bytes, cancellation)?;
                    }
                }
                "resize" => {
                    if arguments.get("cols").is_none() || arguments.get("rows").is_none() {
                        return Err("resize needs cols and rows".into());
                    }
                    terminal.resize(crate::pty::size(arguments)?, cancellation)?;
                }
                _ => terminal.interrupt(cancellation)?,
            }
        }
        if action == "stop" {
            entry.request_stop();
        }
        // A poll ends early when the root exits during it; a stop waits for the tree.
        let end = entry.wait(wait, cancellation, action == "stop");
        entry.report(end, output_limit, output_mode)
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
                        // A final status here is the model learning the outcome.
                        state.reported |= state.outcome.is_some();
                        let mut fields = entry.status(&state);
                        let has_root = state.root.is_some();
                        state.root_reported |= has_root;
                        fields.insert(
                            "command".into(),
                            Value::string(lifecycle::bounded_command(&entry.command, redactor)),
                        );
                        fields.insert(
                            "elapsed_seconds".into(),
                            Value::number(entry.elapsed(&state).as_secs()),
                        );
                        for (stream, name) in entry.streams.iter().zip(["stdout", "stderr"]) {
                            fields.insert(format!("{name}_file"), Value::string(&stream.reference));
                        }
                        Value::Object(fields)
                    })
                    .collect(),
            ),
        )])
    }

    #[cfg(all(test, unix))]
    pub(in crate::tools) fn capture_eof(&self, id: &str) -> Option<[Option<Instant>; 2]> {
        self.scope()
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.capture_probe.as_ref().map(|probe| probe.eof_at()))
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

/// Root-process facts for a final command result.
pub(super) fn root_fields(root: &crate::process::RootExit) -> Vec<(String, Value)> {
    root::fields(root, false)
}

pub(super) fn output_limit(arguments: &Value) -> Result<usize, String> {
    arguments
        .get("output_limit_bytes")
        .map(|value| {
            value
                .as_usize()
                .filter(|value| *value > 0)
                .ok_or_else(|| "output_limit_bytes must be a positive integer".to_string())
        })
        .transpose()
        .map(|value| value.unwrap_or(DEFAULT_OUTPUT_LIMIT).min(MAX_OUTPUT_LIMIT))
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod tests;
