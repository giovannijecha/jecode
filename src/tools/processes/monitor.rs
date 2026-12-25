//! Local transcript updates from saved, credential-masked output. One pending
//! batch per process and one bounded partial line per stream.

use super::{Entry, Registry, Scope, lifecycle::bounded_command};
use crate::{json::Value, output::Spool, redact::Redactor};
use filter::Filter;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

mod filter;
#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_millis(500);
const MAX_LINE: usize = 4096;
const KEEP: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Stdout,
    Stderr,
}

pub(in crate::tools) struct Updates {
    scope: Weak<Scope>,
    monitor: Arc<Mutex<Monitor>>,
}

#[derive(Default)]
struct Monitor {
    generation: Arc<AtomicUsize>,
    filter: Option<Filter>,
    // The user's choice outlives even an unwatch followed by another watch.
    muted: bool,
    lines: [Line; 2],
    pending: Option<Batch>,
}

#[derive(Default)]
struct Line {
    bytes: Vec<u8>,
    skipping: bool,
    withheld: bool,
}

impl Line {
    fn skip(&mut self, bytes: &[u8]) {
        if let Some(&last) = bytes.last() {
            self.skipping = last != b'\n';
        }
        self.skipping |= self.withheld;
    }
}

struct Batch {
    due: Instant,
    count: usize,
    messages: VecDeque<String>,
    stderr: bool,
}

impl Registry {
    pub(in crate::tools) fn monitor_updates(
        &self,
        arguments: &Value,
    ) -> Result<Option<Updates>, String> {
        let filter = arguments.get("notify").map(Filter::parse).transpose()?;
        let scope = self.scope();
        if scope.listener.lock().unwrap().is_none() {
            if filter.is_some() {
                return Err("notify requires the interactive Jecode terminal UI".into());
            }
            return Ok(None);
        }
        Ok(Some(Updates {
            scope: Arc::downgrade(&scope),
            monitor: Arc::new(Mutex::new(Monitor {
                filter,
                ..Monitor::default()
            })),
        }))
    }
}

impl Updates {
    pub(in crate::tools) fn attach(&self, stdout: &mut Spool, stderr: &mut Spool) {
        for (source, spool) in [(Source::Stdout, stdout), (Source::Stderr, stderr)] {
            let scope = self.scope.clone();
            let monitor = Arc::clone(&self.monitor);
            let generation = monitor.lock().unwrap().generation.clone();
            spool.on_output(generation, move |bytes, withheld, started| {
                let wake = monitor
                    .lock()
                    .unwrap()
                    .published(source, bytes, withheld, started);
                if wake && let Some(scope) = scope.upgrade() {
                    scope.notify();
                }
            });
        }
    }

    pub(in crate::tools) fn watch(&self, notify: &Value) -> Result<(), String> {
        let filter = Filter::parse(notify)?;
        let mut monitor = self.monitor.lock().unwrap();
        monitor.reset();
        monitor.filter = Some(filter);
        Ok(())
    }

    pub(in crate::tools) fn unwatch(&self) {
        let mut monitor = self.monitor.lock().unwrap();
        monitor.reset();
        monitor.filter = None;
    }

    #[cfg(test)]
    pub(in crate::tools) fn toggle(&self) -> Result<bool, String> {
        let mut monitor = self.monitor.lock().unwrap();
        if monitor.filter.is_none() {
            return Err("No notifications configured for this process".into());
        }
        monitor.reset();
        monitor.muted = !monitor.muted;
        Ok(!monitor.muted)
    }

    pub(in crate::tools) fn enabled(&self) -> Option<bool> {
        let monitor = self.monitor.lock().unwrap();
        monitor.filter.as_ref().map(|_| !monitor.muted)
    }
}

impl Monitor {
    fn reset(&mut self) {
        self.generation.fetch_add(1, Ordering::Release);
        self.pending = None;
        for line in &mut self.lines {
            // Never interpret the suffix of an old line under a new filter.
            line.skipping |= line.withheld || !line.bytes.is_empty();
            line.bytes.clear();
        }
    }

    fn published(&mut self, source: Source, bytes: &[u8], withheld: bool, started: usize) -> bool {
        let line = &mut self.lines[source as usize];
        line.withheld = withheld;
        if started != self.generation.load(Ordering::Relaxed) {
            // A filter change overtook this write. Track its final boundary,
            // but never replay these bytes under the replacement filter.
            line.skip(bytes);
            return false;
        }
        self.observe(source, bytes)
    }

    /// Returns true only for the first match of a new batch. Wake the listener
    /// after releasing the monitor lock; it may immediately drain the batch.
    fn observe(&mut self, source: Source, bytes: &[u8]) -> bool {
        let line = &mut self.lines[source as usize];
        let Some(filter) = self
            .filter
            .as_ref()
            .filter(|f| !self.muted && f.watches(source))
        else {
            // Even while off, remember whether this stream is mid-line.
            line.skip(bytes);
            return false;
        };
        let empty = self.pending.is_none();
        for part in bytes.split_inclusive(|&b| b == b'\n') {
            if line.skipping || part.len() > MAX_LINE - line.bytes.len() {
                line.bytes.clear();
                line.skipping = part.last() != Some(&b'\n');
                continue;
            }
            line.bytes.extend_from_slice(part);
            if part.last() != Some(&b'\n') {
                continue;
            }
            if let Some(message) = filter.message(&line.bytes) {
                let batch = self.pending.get_or_insert_with(|| Batch {
                    due: Instant::now() + WINDOW,
                    count: 0,
                    messages: VecDeque::new(),
                    stderr: false,
                });
                batch.count = batch.count.saturating_add(1);
                batch.stderr |= source == Source::Stderr;
                if batch.messages.back() != Some(&message) {
                    if batch.messages.len() == KEEP {
                        batch.messages.pop_front();
                    }
                    batch.messages.push_back(message);
                }
            }
            line.bytes.clear();
        }
        empty && self.pending.is_some()
    }
}

impl super::State {
    /// A batch the interface has not taken keeps its finished process listed.
    pub(super) fn update_pending(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(|updates| updates.monitor.lock().unwrap().pending.is_some())
    }
}

impl Entry {
    /// A fixed deadline from the first line prevents continuous output from
    /// postponing delivery. Flush before the final receipt, even on early exit.
    pub(super) fn take_update(
        &self,
        state: &super::State,
        deadline: &mut Option<Instant>,
        redactor: &Redactor,
    ) -> Option<Value> {
        let mut monitor = state.updates.as_ref()?.monitor.lock().unwrap();
        let due = monitor.pending.as_ref()?.due;
        if state.outcome.is_none() && Instant::now() < due {
            *deadline = Some(deadline.map_or(due, |other| other.min(due)));
            return None;
        }
        let batch = monitor.pending.take()?;
        drop(monitor);
        let messages = batch.messages.into_iter().collect::<Vec<_>>().join("\n");
        let mut fields = vec![
            ("type", Value::string("process_update")),
            ("process_id", Value::string(&self.id)),
            ("update_id", Value::string(crate::sessions::identifier())),
            (
                "command",
                Value::string(bounded_command(&self.command, redactor)),
            ),
            ("count", Value::number(batch.count)),
            ("stdout", Value::string(redactor.text(&messages))),
            ("stdout_file", Value::string(&self.streams[0].reference)),
        ];
        if batch.stderr {
            fields.push(("stderr_file", Value::string(&self.streams[1].reference)));
        }
        Some(Value::entries(fields))
    }
}
