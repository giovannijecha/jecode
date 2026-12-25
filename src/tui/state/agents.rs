//! Collaboration receipts keep their own event and position in the Trace.

use super::{Item, State};
use crate::{json::Value, tui::cards::Presentation};

fn label(event: &Value) -> String {
    match event.get("number").and_then(Value::as_usize) {
        Some(number) if number > 0 => format!("Agent {number}"),
        _ => "Agents".into(),
    }
}

/// Whether the runtime recorded the event outside any turn.
pub(in crate::tui) fn outside_turn(event: &Value) -> bool {
    event.get("in_turn") == Some(&Value::Bool(false))
}

impl State {
    /// Insert before streaming prose, as replay does.
    pub fn collaboration_event(&mut self, event: Value) {
        let streaming = matches!(self.items.last(), Some(Item::Streaming { .. }));
        let inside = self.tool_details.active;
        if !inside {
            self.close_tools();
            self.begin_tool_turn();
        }
        let at = self.items.len() - usize::from(streaming);
        let turn_id = self.tool_details.turn_id;
        let open = inside && !streaming;
        if open && let Some(last) = self.open_branch() {
            *last = Some(false);
        }
        let item = Item::Tool {
            id: format!(
                "collaboration:{}",
                event.get("sequence").and_then(Value::as_usize).unwrap_or(0)
            ),
            name: "collaboration".into(),
            arguments: Value::object([("label", Value::string(label(&event)))]),
            summary: String::new(),
            result: Some(event),
            change: None,
            last: if open { None } else { Some(true) },
            presentation: Presentation {
                turn_id,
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
}
