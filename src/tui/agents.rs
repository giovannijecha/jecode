//! Collaboration runtime bridge: live receipts, auto-continuation and quit guards.

use super::App;
use crate::json::Value;

pub(super) fn value<'a>(record: &'a Value, key: &str) -> &'a str {
    record.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn number(record: &Value, key: &str) -> usize {
    record.get(key).and_then(Value::as_usize).unwrap_or(0)
}

/// These actions have durable collaboration receipts in the transcript.
/// Inspection, including recorded edit history, keeps its ordinary Trace receipt.
pub(super) fn receipt_replaces_tool(arguments: &Value) -> bool {
    matches!(
        value(arguments, "action"),
        "create" | "update" | "review" | "stop" | "close"
    )
}

/// A collaborator still on its assignment, which quitting would interrupt.
pub(super) fn working(record: &Value) -> bool {
    matches!(status(record), "running" | "stopping" | "queued")
}

pub(super) fn status(record: &Value) -> &'static str {
    match value(record, "state") {
        "running" => "running",
        "returned" | "failed" if record.get("reviewed") == Some(&Value::Bool(true)) => "reviewed",
        "returned" => "returned",
        "failed" => "failed",
        "stopping" => "stopping",
        "stopped" => "stopped",
        "unknown" => "outcome unknown",
        _ => "queued",
    }
}

impl App {
    pub(super) fn watch_collaboration(&self) {
        if let Some(terminal) = &self.terminal {
            let waker = terminal.waker();
            self.collaboration_observer.on_receipt(move || waker.wake());
        }
    }

    pub(super) fn collaboration_ready(&self) -> bool {
        self.collaboration_auto_resume
            && self.collaboration_return_pending
            && self.can_dispatch()
            && self.state.queue.is_empty()
    }

    pub(super) fn start_collaboration_continuation(&mut self) -> bool {
        if !self.collaboration_ready() {
            return false;
        }
        if self
            .agent
            .as_ref()
            .is_none_or(|agent| !agent.can_continue_collaboration())
        {
            // A return already included in the final response is only a
            // receipt. Do not replace its statistics with an empty turn.
            self.collaboration_return_pending = false;
            return false;
        }
        let agent = self.hold();
        self.collaboration_return_pending = false;
        self.state.begin_tool_turn();
        self.state.activity = Some(super::activity::Activity::new());
        self.state.backend_failure = None;
        self.state.status = "Reviewing collaborator work…".into();
        self.run_worker(super::Worker::continue_collaboration(agent));
        true
    }

    pub(super) fn refresh_agents(&mut self) -> bool {
        let mut dirty = self.refresh_records();
        let (cursor, events) = self
            .collaboration_observer
            .events_since(self.collaboration_cursor);
        self.collaboration_cursor = cursor;
        for event in events {
            dirty |= self.show_collaboration(event);
        }
        dirty
    }

    /// Copies only the records written since the last refresh: each one
    /// carries every tool result of its collaborator.
    fn refresh_records(&mut self) -> bool {
        let Some(entries) = self
            .collaboration_observer
            .snapshot_since(&self.collaboration_records)
        else {
            return false;
        };
        let before: Vec<String> = self
            .state
            .collaboration
            .iter()
            .map(|record| value(record, "id").to_owned())
            .collect();
        let mut previous: std::collections::HashMap<String, Value> =
            std::mem::take(&mut self.state.collaboration)
                .into_iter()
                .map(|record| (value(&record, "id").to_owned(), record))
                .collect();
        let mut changed = entries.len() != before.len();
        let mut records = Vec::with_capacity(entries.len());
        self.collaboration_records.clear();
        for (index, ((id, revision), record)) in entries.into_iter().enumerate() {
            changed |= before.get(index) != Some(&id);
            let record = match record {
                Some(record) => {
                    let record = self.archive.redactor.value(&record);
                    changed |= previous.get(&id) != Some(&record);
                    record
                }
                None => match previous.remove(&id) {
                    Some(record) => record,
                    // Shown records were replaced elsewhere; read them all.
                    None => {
                        self.collaboration_records.clear();
                        return self.refresh_records();
                    }
                },
            };
            self.collaboration_records.push((id, revision));
            records.push(record);
        }
        self.state.collaboration = records;
        if changed {
            self.state.changed();
        }
        changed
    }

    pub(super) fn show_collaboration(&mut self, event: Value) -> bool {
        let sequence = number(&event, "sequence");
        if !self.collaboration_seen.insert(sequence) {
            return false;
        }
        if value(&event, "kind") == "returned" {
            self.collaboration_return_pending = true;
        }
        self.state
            .collaboration_event(self.archive.redactor.value(&event));
        true
    }

    pub(super) fn reset_agents_observer(&mut self) {
        if let Some(agent) = &self.agent {
            self.collaboration_observer = agent.collaboration();
            self.watch_collaboration();
        }
        self.collaboration_cursor = 0;
        self.collaboration_records.clear();
        self.collaboration_seen.clear();
        self.collaboration_receipt_calls.clear();
        self.collaboration_return_pending = false;
        self.collaboration_auto_resume = true;
        self.process_auto_resume = true;
        self.refresh_agents();
    }
}

#[cfg(test)]
#[path = "agents/tests.rs"]
mod tests;
