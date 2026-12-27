//! Open assignments and read-only reports for this conversation.

use super::{App, editor::Editor, terminal::Key};
use crate::json::Value;

#[derive(Default)]
pub(super) struct Panel {
    pub filter: Editor,
    pub selected: usize,
    pub expanded: Option<String>,
    pub offset: usize,
}

pub(super) fn detail(record: &Value) -> &str {
    match value(record, "state") {
        "returned" => record
            .get("report")
            .map(|report| value(report, "text"))
            .filter(|s| !s.is_empty())
            .unwrap_or("No report supplied"),
        "running" => "Working on this assignment",
        "queued" => "Waiting to start",
        "stopping" => "Waiting for the assignment to stop",
        "stopped" => "Assignment stopped",
        _ => match value(record, "error") {
            "" => "No result available",
            error => error,
        },
    }
}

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

pub(super) fn list<'a>(record: &'a Value, key: &str) -> Vec<&'a Value> {
    record
        .get(key)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| items.iter().collect())
}

pub(super) fn label(record: &Value) -> String {
    format!("AGENT {}", number(record, "number"))
}

/// The first failed command check from structured tool results.
pub(super) fn failed_check(record: &Value) -> Option<&str> {
    for tool in list(record, "tools") {
        if !matches!(value(tool, "name"), "bash" | "exec") {
            continue;
        }
        let Some(result) = tool.get("result") else {
            continue;
        };
        if crate::events::not_run(result).is_none() && failed_command(result) {
            return Some(value(tool, "text"))
                .filter(|summary| !summary.is_empty())
                .or_else(|| result.get("error").and_then(Value::as_str))
                .or(Some("Command failed"));
        }
    }
    None
}

fn failed_command(result: &Value) -> bool {
    result
        .get("error")
        .is_some_and(|error| error != &Value::Null)
        || result.get("cancelled") == Some(&Value::Bool(true))
        || result.get("timed_out") == Some(&Value::Bool(true))
        || matches!(
            crate::events::process_status(result),
            Some("stopped" | "timed_out")
        )
        || result
            .get("exit_code")
            .is_some_and(|code| code != &Value::number(0) && code != &Value::Null)
}

/// A collaborator still on its assignment, which quitting would interrupt.
pub(super) fn working(record: &Value) -> bool {
    matches!(status(record), "running" | "stopping" | "queued")
}

pub(super) fn status(record: &Value) -> &'static str {
    match value(record, "state") {
        "running" => "running",
        "returned" | "failed" if record.get("reviewed") == Some(&Value::Bool(true)) => "reviewed",
        "returned" if failed_check(record).is_some() => "failed check · main review",
        "returned" => "returned · main review",
        "failed" => "failed · main review",
        "stopping" => "stopping",
        "stopped" => "stopped",
        "unknown" => "outcome unknown",
        _ => "queued",
    }
}

impl Panel {
    fn reconcile(&mut self, records: &[Value]) {
        let filtered = self.filtered(records);
        if let Some(id) = &self.expanded {
            if let Some(at) = filtered
                .iter()
                .position(|&i| value(&records[i], "id") == id)
            {
                self.selected = at;
                return;
            }
            self.expanded = None;
        }
        self.selected = self.selected.min(filtered.len().saturating_sub(1));
    }

    pub fn filtered(&self, records: &[Value]) -> Vec<usize> {
        let query = self.filter.text.trim().to_lowercase();
        records
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                r.get("closed") != Some(&Value::Bool(true))
                    && (query.is_empty()
                        || [
                            value(r, "id"),
                            &label(r),
                            value(r, "title"),
                            status(r),
                            detail(r),
                        ]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query)))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn reset_filter(&mut self) {
        self.selected = 0;
        self.expanded = None;
        self.offset = 0;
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
            if let Some(panel) = &mut self.state.agents_panel {
                panel.reconcile(&self.state.collaboration);
            }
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
    pub(super) fn open_agents(&mut self) {
        self.state.close_panels();
        self.state.agents_panel = Some(Panel::default());
        self.refresh_agents();
    }

    pub(super) fn agents_text(&mut self, text: &str) {
        let Some(panel) = &mut self.state.agents_panel else {
            return;
        };
        if panel.filter.insert(&text.replace('\n', " ")) {
            panel.reset_filter();
        }
    }

    pub(super) fn agents_scroll(&mut self, amount: i16) {
        let steps = usize::from(amount.unsigned_abs().min(30));
        if steps == 0 {
            return;
        }
        let room = super::view::agents_capacity(&self.state).max(1);
        let records = &self.state.collaboration;
        let Some(panel) = &mut self.state.agents_panel else {
            return;
        };
        let filtered = panel.filtered(records);
        let Some(&index) = filtered.get(panel.selected) else {
            return;
        };
        if panel.expanded.is_some() {
            let rows = super::view::agents::report(&records[index], self.state.width).len();
            let page = room.saturating_sub(1).max(1);
            let last = rows.saturating_sub(page);
            let current = panel.offset.min(last);
            panel.offset = if amount < 0 {
                current.saturating_sub(steps)
            } else {
                (current + steps).min(last)
            };
        } else {
            let last = filtered.len().saturating_sub(1);
            panel.selected = if amount < 0 {
                panel.selected.saturating_sub(steps)
            } else {
                (panel.selected + steps).min(last)
            };
        }
    }

    pub(super) fn agents_key(&mut self, key: Key) {
        let room = super::view::agents_capacity(&self.state).max(1);
        let records = &self.state.collaboration;
        let Some(panel) = &mut self.state.agents_panel else {
            return;
        };
        if key.code == 27 || key.ctrl() && key.code == 67 {
            if panel.expanded.take().is_none() {
                self.state.agents_panel = None;
            }
            return;
        }
        if key.ctrl() || key.alt() {
            return;
        }
        if matches!(key.code, 8 | 37 | 39 | 46) {
            if panel.filter.key(key) && matches!(key.code, 8 | 46) {
                panel.reset_filter();
            }
            return;
        }
        let filtered = panel.filtered(records);
        let Some(&index) = filtered.get(panel.selected) else {
            return;
        };
        if key.code == 13 {
            if panel.expanded.take().is_none() {
                panel.expanded = Some(value(&records[index], "id").into());
            }
            panel.offset = 0;
            return;
        }
        if panel.expanded.is_some() {
            let rows = super::view::agents::report(&records[index], self.state.width).len();
            let page = room.saturating_sub(1).max(1);
            let last = rows.saturating_sub(page);
            panel.offset = position(panel.offset.min(last), key.code, page, last);
        } else {
            panel.selected = position(panel.selected, key.code, room, filtered.len() - 1);
        }
    }
}

pub(super) fn position(at: usize, code: u16, page: usize, last: usize) -> usize {
    match code {
        38 => at.saturating_sub(1),
        40 => (at + 1).min(last),
        33 => at.saturating_sub(page),
        34 => (at + page).min(last),
        36 => 0,
        35 => last,
        _ => at,
    }
}

#[cfg(test)]
#[path = "agents/tests.rs"]
mod tests;
