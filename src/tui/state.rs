use super::{
    activity::Activity,
    cards::Presentation,
    drafts::{History, Queue},
    editor::Editor,
    feedback::Feedback,
    information::Information,
    suggestions::Suggestions,
};
use crate::backend::FailureReason;
use crate::json::Value;

mod agents;
mod events;
mod process_rows;
pub(super) mod rows;

#[derive(Clone, Copy)]
pub enum Kind {
    User,
    Assistant,
    Notice,
    Warning,
    Error,
}
pub enum Item {
    TurnSummary {
        elapsed: std::time::Duration,
        usage: crate::agent::TurnUsage,
    },
    Streaming {
        text: String,
    },
    Text {
        kind: Kind,
        text: String,
    },
    Tool {
        id: String,
        name: String,
        arguments: Value,
        result: Option<Value>,
        last: Option<bool>,
        presentation: Presentation,
    },
}
impl Item {
    pub fn is_visible(&self) -> bool {
        match self {
            Self::Streaming { text }
            | Self::Text {
                kind: Kind::Assistant,
                text,
            } => !text.trim().is_empty(),
            Self::Tool { .. } => true,
            Self::Text {
                kind: Kind::Notice | Kind::Warning,
                ..
            } => false,
            _ => true,
        }
    }
}
pub struct State {
    pub items: Vec<Item>,
    pub editor: Editor,
    pub(super) write_hint: super::motion::WriteHint,
    pub status: String,
    pub generation: u64,
    pub revision: u64,
    /// Visible conversation output, independent of presentation-only reflow.
    pub output_revision: u64,
    pub tool_revision: u64,
    pub tool_details: tools::ToolDetails,
    pub width: usize,
    pub height: usize,
    pub effort: String,
    pub history: History,
    pub queue: Queue,
    pub suggestions: Suggestions,
    pub activity: Option<Activity>,
    pub notice: Option<Feedback>,
    pub copy_notice: Option<Feedback>,
    pub progress: Option<Feedback>,
    /// A retry temporarily overlays maintenance without replacing its clock.
    pub recovery: Option<Feedback>,
    /// How the last turn in this conversation ended, independent of notices.
    pub ending: Option<Feedback>,
    pub backend_failure: Option<(FailureReason, String)>,
    pub information: Option<Information>,
    pub selector: Option<super::selector::Selector>,
    pub setup_error: Option<String>,
    pub processes: Option<super::processes::Panel>,
    pub collaboration: Vec<Value>,
    pub agents_panel: Option<super::agents::Panel>,
    /// The conversation mode beside the draft.
    pub mode: crate::mode::Mode,
    pub todo_plan: Option<crate::todo::Plan>,
    pub todo_panel: Option<super::todo::Panel>,
    /// Decides which todo_list calls create a plan; only those have a row.
    pub todo_calls: super::todo::Calls,
    /// The latest provider usage snapshot for the footer; None renders no indicator.
    pub context: Option<crate::context::Status>,
    /// The quit guard is open: the background processes by command and id.
    pub quitting: Option<Vec<(String, String)>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            items: vec![],
            editor: Editor::default(),
            write_hint: Default::default(),
            status: "Ready".into(),
            generation: 0,
            revision: 0,
            output_revision: 0,
            tool_revision: 0,
            tool_details: tools::ToolDetails::default(),
            width: 80,
            height: 24,
            effort: "default".into(),
            history: History::default(),
            queue: Queue::default(),
            suggestions: Suggestions::default(),
            activity: None,
            notice: None,
            copy_notice: None,
            progress: None,
            recovery: None,
            ending: None,
            backend_failure: None,
            information: None,
            selector: None,
            setup_error: None,
            processes: None,
            collaboration: Vec::new(),
            agents_panel: None,
            mode: Default::default(),
            todo_plan: None,
            todo_panel: None,
            todo_calls: Default::default(),
            context: None,
            quitting: None,
        }
    }
}
impl State {
    pub fn message(&mut self, kind: Kind, text: &str) {
        if matches!(kind, Kind::Assistant | Kind::Notice) && text.trim().is_empty() {
            return;
        }
        self.close_tools();
        if matches!(kind, Kind::Notice | Kind::Warning | Kind::Error) {
            self.notify(Feedback::result(kind, text));
            return;
        }
        self.changed();
        self.output_changed();
        self.items.push(Item::Text {
            kind,
            text: text.into(),
        });
    }
    pub fn turn_summary(&mut self, elapsed: std::time::Duration, usage: crate::agent::TurnUsage) {
        self.changed();
        self.output_changed();
        self.items.push(Item::TurnSummary { elapsed, usage });
    }
    /// A failed turn keeps its diagnostic as the turn's last transcript row.
    pub fn diagnostic(&mut self, text: &str) {
        self.close_tools();
        self.changed();
        self.output_changed();
        self.items.push(Item::Text {
            kind: Kind::Error,
            text: text.into(),
        });
    }
    fn open_branch(&mut self) -> Option<&mut Option<bool>> {
        self.items.iter_mut().rev().find_map(|item| match item {
            Item::Tool { last, .. } if last.is_none() => Some(last),
            _ => None,
        })
    }
    pub fn close_tools(&mut self) {
        if let Some(last) = self.open_branch() {
            *last = Some(true);
            self.changed();
        }
    }
    /// Closes every dock panel and dismisses slash completion in one place.
    pub fn close_panels(&mut self) {
        self.information = None;
        self.selector = None;
        self.processes = None;
        self.agents_panel = None;
        self.todo_panel = None;
        self.suggestions.dismiss();
    }

    pub fn has_panel(&self) -> bool {
        self.selector.is_some()
            || self.information.is_some()
            || self.processes.is_some()
            || self.agents_panel.is_some()
            || self.todo_panel.is_some()
    }

    pub fn clear(&mut self) {
        self.finish_stream();
        self.close_tools();
        self.items.clear();
        self.write_hint = Default::default();
        self.tool_details = tools::ToolDetails::default();
        self.generation = self.generation.wrapping_add(1);
        self.changed();
        self.status = "Ready".into();
        self.clear_notice();
        self.clear_copy_notice();
        self.ending = None;
        self.clear_progress();
        self.backend_failure = None;
        self.close_panels();
        self.todo_plan = None;
        self.todo_calls = Default::default();
        self.collaboration.clear();
    }
    /// Only the tail after the already settled prefix can still be open.
    pub fn settled_len(&self, prefix: usize) -> usize {
        self.items[prefix..]
            .iter()
            .position(|item| {
                matches!(
                    item,
                    Item::Streaming { .. }
                        | Item::Tool { result: None, .. }
                        | Item::Tool { last: None, .. }
                )
            })
            .map_or(self.items.len(), |index| prefix + index)
    }
    pub fn finish_stream(&mut self) {
        if let Some(Item::Streaming { text }) = self.items.last_mut() {
            let text = std::mem::take(text);
            *self.items.last_mut().unwrap() = Item::Text {
                kind: Kind::Assistant,
                text,
            };
            self.changed();
        }
    }
    pub fn settle_tools(&mut self, archive: &crate::export::Archive) {
        self.changed();
        let messages = archive.messages.lock().unwrap();
        let mut settled = Vec::new();
        for (index, item) in self.items.iter_mut().enumerate() {
            if let Item::Tool {
                id,
                result,
                presentation,
                ..
            } = item
                && result.is_none()
            {
                let captured = messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message.get("role").and_then(Value::as_str) == Some("tool")
                            && message
                                .get("tool_call_id")
                                .and_then(Value::as_str)
                                .is_some_and(|candidate| archive.redactor.text(candidate) == *id)
                    })
                    .and_then(|message| message.get("content").and_then(Value::as_str))
                    .and_then(|content| crate::json::parse(content).ok())
                    .unwrap_or_else(|| {
                        Value::object([(
                            "error",
                            Value::string("Turn ended before a result was received"),
                        )])
                    });
                *result = Some(archive.redactor.value(&captured));
                presentation.finish();
                settled.push(index);
            }
        }
        drop(messages);
        if !settled.is_empty() {
            self.output_changed();
        }
        for index in settled {
            self.completed_tool(index);
        }
    }
    pub fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
    fn output_changed(&mut self) {
        self.output_revision = self.output_revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
mod tools;
