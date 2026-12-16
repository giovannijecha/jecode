//! Opted-in stdout messages for the local transcript only. One pending batch per
//! process; neither a slow UI nor a missing newline can grow the buffer forever.

use super::{Entry, Registry, lifecycle::bounded_command};
use crate::{json::Value, output::Spool, redact::Redactor};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_millis(500);
const MAX_LINE: usize = 4096;
const KEEP: usize = 5;

#[derive(Default)]
pub(in crate::tools) struct Updates(Arc<Mutex<Option<Batch>>>);

struct Batch {
    due: Instant,
    count: usize,
    messages: VecDeque<String>,
}

impl Registry {
    pub(in crate::tools) fn monitor_prefix<'a>(
        &self,
        arguments: &'a Value,
    ) -> Result<Option<&'a str>, String> {
        let Some(prefix) = arguments.get("notify_prefix") else {
            return Ok(None);
        };
        let prefix = prefix
            .as_str()
            .filter(|s| {
                (1..=64).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .ok_or("notify_prefix must be 1–64 ASCII letters, digits, underscores or hyphens")?;
        let scope = self.scope();
        if scope.listener.lock().unwrap().is_none() {
            return Err("notify_prefix requires the interactive Jecode terminal UI".into());
        }
        Ok(Some(prefix))
    }

    pub(in crate::tools) fn monitor_updates(&self, prefix: &str, stdout: &mut Spool) -> Updates {
        let scope = Arc::downgrade(&self.scope());
        let prefix = format!("{prefix} ");
        let updates = Updates::default();
        let pending = Arc::clone(&updates.0);
        let mut line = Vec::new();
        stdout.on_output(move |bytes| {
            for part in bytes.split_inclusive(|&b| b == b'\n') {
                // Keep one extra byte to distinguish oversized lines. Never
                // reinterpret their suffix as the start of a new message.
                line.extend(part.iter().take(MAX_LINE + 1 - line.len()));
                if part.last() != Some(&b'\n') {
                    continue;
                }
                if line.len() <= MAX_LINE
                    && let Ok(text) = std::str::from_utf8(&line)
                    && let Some(message) = text.strip_prefix(&prefix).map(str::trim)
                    && !message.is_empty()
                {
                    let mut batch = pending.lock().unwrap();
                    let wake = batch.is_none();
                    let current = batch.get_or_insert_with(|| Batch {
                        due: Instant::now() + WINDOW,
                        count: 0,
                        messages: VecDeque::new(),
                    });
                    current.count = current.count.saturating_add(1);
                    if current.messages.len() == KEEP {
                        current.messages.pop_front();
                    }
                    current.messages.push_back(message.to_owned());
                    drop(batch);
                    if wake && let Some(scope) = scope.upgrade() {
                        scope.notify();
                    }
                }
                line.clear();
            }
        });
        updates
    }
}

impl super::State {
    /// A batch the interface has not taken keeps its finished process listed.
    pub(super) fn update_pending(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(|updates| updates.0.lock().unwrap().is_some())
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
        let mut pending = state.updates.as_ref()?.0.lock().unwrap();
        let due = pending.as_ref()?.due;
        if state.outcome.is_none() && Instant::now() < due {
            *deadline = Some(deadline.map_or(due, |other| other.min(due)));
            return None;
        }
        let batch = pending.take()?;
        drop(pending);
        let messages = batch.messages.into_iter().collect::<Vec<_>>().join("\n");
        Some(Value::object([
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
        ]))
    }
}
