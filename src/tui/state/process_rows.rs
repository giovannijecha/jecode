//! Process receipts retain their own payload and timing in the Trace.

use super::{Item, State};
use crate::{json::Value, tui::cards::Presentation};
use std::time::Duration;

impl State {
    /// Streaming text follows the current receipt and does not close it.
    pub(in crate::tui) fn open_alert(&self) -> Option<usize> {
        let at = self.items.len().checked_sub(
            1 + usize::from(matches!(self.items.last(), Some(Item::Streaming { .. }))),
        )?;
        match &self.items[at] {
            Item::Tool {
                id, presentation, ..
            } if id.starts_with("process-update:")
                && presentation.trace_group == self.tool_details.trace_group =>
            {
                Some(at)
            }
            _ => None,
        }
    }

    /// Only merge a live update into its immediate predecessor. Keep the
    /// original position, turn and receipt ID. Replay already has
    /// the final snapshots and never has to guess which groups were adjacent.
    pub(in crate::tui) fn extend_alert(&mut self, next: &Value) -> Option<(usize, Value)> {
        if next.get("type")?.as_str()? != "process_update" {
            return None;
        }
        let at = self.open_alert()?;
        let Item::Tool {
            result: Some(previous),
            presentation,
            ..
        } = &mut self.items[at]
        else {
            return None;
        };
        if previous.get("process_id") != next.get("process_id") {
            return None;
        }
        let count = previous
            .get("count")?
            .as_usize()?
            .saturating_add(next.get("count")?.as_usize()?);
        let mut lines = previous
            .get("stdout")?
            .as_str()?
            .lines()
            .chain(next.get("stdout")?.as_str()?.lines())
            .collect::<Vec<_>>();
        lines.dedup();
        let text = lines[lines.len().saturating_sub(5)..].join("\n");
        let Value::Object(fields) = previous else {
            return None;
        };
        fields.insert("count".into(), Value::number(count));
        fields.insert("stdout".into(), Value::string(text));
        if let Some(reference) = next.get("stderr_file") {
            fields.insert("stderr_file".into(), reference.clone());
        }
        let event = previous.clone();
        let start = presentation.trace_start;
        self.tool_changed(start..start + 1);
        self.output_changed();
        self.changed();
        Some((at, event))
    }

    /// Insert a receipt before any streaming prose, returning its position for
    /// persistence.
    pub fn process_receipt(&mut self, result: Value) -> usize {
        let streaming = matches!(self.items.last(), Some(Item::Streaming { .. }));
        let inside = self.tool_details.active;
        if !inside {
            self.close_tools();
            self.begin_tool_turn();
        }
        let at = self.items.len() - usize::from(streaming);
        let open = inside && !streaming;
        if open && let Some(last) = self.open_branch() {
            *last = Some(false);
        }
        let text = |key| {
            result
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let id = text("process_id");
        let row_id = match text("type").as_str() {
            "process_root_exited" => format!("process-root:{id}"),
            "process_update" => format!("process-update:{}", text("update_id")),
            _ => format!("process:{id}"),
        };
        let elapsed = result
            .get("elapsed_ms")
            .and_then(Value::as_usize)
            .map(|milliseconds| Duration::from_millis(milliseconds as u64));
        let item = Item::Tool {
            id: row_id,
            name: "process".into(),
            arguments: Value::object([
                ("command", Value::string(text("command"))),
                ("process_id", Value::string(id)),
            ]),
            result: Some(result),
            last: if open { None } else { Some(true) },
            presentation: Presentation {
                elapsed,
                trace_group: self.tool_details.trace_group,
                ..Presentation::default()
            },
        };
        self.items.insert(at, item);
        self.changed();
        self.output_changed();
        self.index_tool(at);
        self.completed_tool(at);
        if !inside {
            self.finish_tool_turn();
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{events::Event, tui::state::Kind};

    fn finished(id: &str, code: usize) -> Value {
        Value::object([
            ("process_id", Value::string(id)),
            ("command", Value::string("cargo test --locked")),
            ("status", Value::string("exited")),
            ("exit_code", Value::number(code)),
            ("elapsed_ms", Value::number(134_000)),
            ("stdout", Value::string("")),
            ("stderr", Value::string("")),
        ])
    }

    fn rows(state: &State) -> String {
        state
            .rows()
            .iter()
            .flatten()
            .map(|row| row.plain())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn state() -> State {
        State {
            width: 80,
            height: 24,
            ..State::default()
        }
    }

    #[test]
    fn a_root_notice_and_the_final_result_keep_distinct_receipts() {
        let mut state = state();
        let mut root = finished("process-1", 7);
        if let Value::Object(fields) = &mut root {
            fields.insert("type".into(), Value::string("process_root_exited"));
            fields.insert("status".into(), Value::string("running"));
            fields.remove("exit_code");
            fields.insert(
                "root_process".into(),
                Value::object([
                    ("pid", Value::number(40)),
                    ("status", Value::string("exited")),
                    ("exit_code", Value::number(7)),
                ]),
            );
            fields.insert(
                "waiting_for".into(),
                Value::string("supervised descendants"),
            );
        }
        state.process_receipt(root);
        state.process_receipt(finished("process-1", 7));
        let ids: Vec<_> = state
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Tool { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["process-root:process-1", "process:process-1"]);
        assert!(rows(&state).contains("root exit 7"));
        assert!(rows(&state).contains(" · exit 7"));
    }

    #[test]
    fn outside_a_turn_it_is_a_lone_row_named_after_its_command() {
        let mut state = state();
        state.message(Kind::User, "Build it.");
        state.process_receipt(finished("process-1", 1));
        assert!(!state.tool_details.active);
        let shown = rows(&state);
        assert!(shown.contains("↳ process"), "{shown}");
        assert!(shown.contains("cargo test --locked"), "{shown}");
        assert!(shown.contains("exit 1"), "{shown}");
    }

    #[test]
    fn a_process_killed_by_a_signal_is_not_a_success() {
        let mut state = state();
        let mut killed = finished("process-1", 0);
        if let Value::Object(fields) = &mut killed {
            fields.insert("exit_code".into(), Value::Null);
        }
        state.process_receipt(killed);
        let shown = rows(&state);
        assert!(shown.contains("exit unknown"), "{shown}");
    }

    #[test]
    fn a_success_is_quiet_with_its_time() {
        let mut state = state();
        state.process_receipt(finished("process-1", 0));
        let shown = rows(&state);
        assert!(shown.contains("exit 0 · 2m 14s"), "{shown}");
    }

    #[test]
    fn inside_a_turn_it_joins_the_trace_and_never_splits_streaming_prose() {
        let mut state = state();
        state.begin_tool_turn();
        state.event(Event::ToolStarted {
            id: "one".into(),
            name: "bash".into(),
            arguments: Value::object([("command", Value::string("true"))]),
        });
        state.event(Event::ToolFinished {
            id: "one".into(),
            name: "bash".into(),
            summary: "exit 0".into(),
            result: Value::object([("exit_code", Value::number(0))]),
        });
        state.event(Event::Streaming {
            text: "Working on it".into(),
        });
        state.process_receipt(finished("process-1", 0));
        assert!(state.tool_details.active);
        assert!(matches!(state.items.last(), Some(Item::Streaming { .. })));
        let shown = rows(&state);
        assert_eq!(shown.matches('↳').count(), 1);
        assert!(shown.contains("cargo test --locked"), "{shown}");
    }
}

#[cfg(test)]
mod alert_tests {
    use super::*;

    fn alert(process: &str, message: &str, count: usize) -> Value {
        Value::object([
            ("type", Value::string("process_update")),
            ("process_id", Value::string(process)),
            ("command", Value::string("build")),
            ("update_id", Value::string("first")),
            ("stdout", Value::string(message)),
            ("count", Value::number(count)),
        ])
    }

    #[test]
    fn adjacent_alerts_keep_their_anchor_and_only_five_recent_messages() {
        let mut state = super::tests::state();
        let first = state.process_receipt(alert("a", "one\ntwo\nthree", 3));
        let length = state.items.len();
        let (at, merged) = state
            .extend_alert(&alert("a", "three\nfour\nfive\nsix", 4))
            .unwrap();
        assert_eq!(at, first);
        assert_eq!(length, state.items.len());
        assert_eq!(merged.get("count").and_then(Value::as_usize), Some(7));
        assert_eq!(
            merged.get("stdout").and_then(Value::as_str),
            Some("two\nthree\nfour\nfive\nsix")
        );
        state.extend_alert(&alert("a", "after cancel", 1)).unwrap();
        assert!(state.extend_alert(&alert("b", "other", 1)).is_none());
        state.begin_tool_turn();
        assert!(state.extend_alert(&alert("a", "new turn", 1)).is_none());
    }
}
