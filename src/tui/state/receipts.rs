//! Process and collaboration receipts retain their own payload and position in the Trace.

use super::{Item, State};
use crate::{json::Value, tui::cards::Presentation};

/// Whether the runtime recorded the event outside any turn.
pub(in crate::tui) fn outside_turn(event: &Value) -> bool {
    event.get("in_turn") == Some(&Value::Bool(false))
}

impl State {
    fn insert_receipt(&mut self, id: String, name: &'static str, result: Value) -> usize {
        let streaming = matches!(self.items.last(), Some(Item::Streaming { .. }));
        let inside = self.tool_details.active;
        if !inside {
            self.begin_tool_turn();
        }
        let at = self.items.len() - usize::from(streaming);
        let item = Item::Tool {
            id,
            name: name.into(),
            result: Some(result),
            presentation: Presentation {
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

    /// Insert before streaming prose, as replay does.
    pub fn collaboration_event(&mut self, event: Value) {
        let id = format!(
            "collaboration:{}",
            event.get("sequence").and_then(Value::as_usize).unwrap_or(0)
        );
        self.insert_receipt(id, "collaboration", event);
    }

    /// Places a saved event where it was shown live. Replay keeps a recorded
    /// turn open until the next one starts, so an event recorded outside a
    /// turn closes it and stays lone; one recorded in a turn after that
    /// reopens it for the continuation that followed.
    pub fn resumed_collaboration(&mut self, event: Value, turn_recorded: bool) {
        if outside_turn(&event) {
            self.finish_tool_turn();
        } else if turn_recorded && !self.tool_details.active {
            self.begin_tool_turn();
        }
        self.collaboration_event(event);
    }

    /// Insert a receipt before any streaming prose, returning its position for
    /// persistence.
    pub fn process_receipt(&mut self, result: Value) -> usize {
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
            _ => format!("process:{id}"),
        };
        self.insert_receipt(row_id, "process", result)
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
        assert_eq!(rows(&state).matches("tool use").count(), 2);
    }

    #[test]
    fn outside_a_turn_it_is_a_lone_tool_use_row() {
        let mut state = state();
        state.message(Kind::User, "Build it.");
        state.process_receipt(finished("process-1", 1));
        assert!(!state.tool_details.active);
        let shown = rows(&state);
        assert!(shown.contains("─ tool use ─"), "{shown}");
        assert!(!shown.contains("cargo test --locked"), "{shown}");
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
        assert_eq!(shown.matches("tool use").count(), 1);
        assert!(shown.contains("─ tool use · 2 ─"), "{shown}");
        assert!(!shown.contains("cargo test --locked"), "{shown}");
    }
}
