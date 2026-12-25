use crate::events::description;
use crate::events::{Event, EventSink};
use std::collections::HashMap;
use std::io::Write;

struct ActiveCall {
    target: String,
    distinguish: bool,
}

pub struct Console<'a, O, E> {
    output: &'a mut O,
    status: &'a mut E,
    waiting_shown: bool,
    active: HashMap<String, ActiveCall>,
}

impl<'a, O: Write, E: Write> Console<'a, O, E> {
    pub fn new(output: &'a mut O, status: &'a mut E) -> Self {
        Self {
            output,
            status,
            waiting_shown: false,
            active: HashMap::new(),
        }
    }

    /// Report even billed failures without masking the original turn error.
    pub fn finish(
        &mut self,
        result: Result<(), String>,
        charges: Option<String>,
    ) -> Result<(), String> {
        if let Some(summary) = charges {
            result.and(self.status_line(&format!("[{summary}]")))
        } else {
            result
        }
    }

    fn status_line(&mut self, text: &str) -> Result<(), String> {
        writeln!(self.status, "{text}")
            .and_then(|_| self.status.flush())
            .map_err(|error| format!("Could not display agent output: {error}"))
    }

    /// Questions are asked through the chat's own input flow.
    pub fn output(&mut self) -> &mut O {
        self.output
    }
}

impl<O: Write, E: Write> EventSink for Console<'_, O, E> {
    fn emit(&mut self, event: Event) -> Result<(), String> {
        let text = match event {
            Event::Collaboration { event } => collaboration_line(&event),
            Event::Message { text } => {
                return writeln!(self.output, "{text}")
                    .and_then(|_| self.output.flush())
                    .map_err(|error| format!("Could not display agent output: {error}"));
            }
            Event::Waiting { model } => {
                if self.waiting_shown {
                    return Ok(());
                }
                self.waiting_shown = true;
                format!("[waiting for model: {model}]")
            }
            Event::ToolStarted {
                id,
                name,
                arguments,
            } => {
                let target = clean(&description(&name, &arguments));
                let overlap = !self.active.is_empty();
                if overlap {
                    for call in self.active.values_mut() {
                        call.distinguish = true;
                    }
                }
                let explicit = arguments
                    .get("execution")
                    .and_then(crate::json::Value::as_str)
                    == Some("parallel");
                self.active.insert(
                    id,
                    ActiveCall {
                        target: target.clone(),
                        distinguish: overlap || explicit,
                    },
                );
                format!("[tool: {name}] {target}")
            }
            Event::ToolFinished {
                id, name, summary, ..
            } => {
                let suffix = self
                    .active
                    .remove(&id)
                    .filter(|call| call.distinguish && !call.target.is_empty())
                    .map_or_else(String::new, |call| format!(" {}", call.target));
                format!("[{name}: {}]{suffix}", clean(&summary))
            }
            Event::Preparing => {
                self.active.clear();
                return Ok(());
            }
            Event::ProcessFinished { process } => format!(
                "[process: {}] {} · {}",
                process.label(),
                clean(&process.command),
                process.id
            ),
            Event::ProcessRootExited { process } => format!(
                "[process: {}] {} · {}",
                process.label(),
                clean(&process.command),
                process.id
            ),
            Event::Recovering {
                attempt,
                delay,
                error,
                ..
            } => format!(
                "[reconnecting: attempt {attempt}, waiting {:.1}s] {error}",
                delay.as_secs_f64()
            ),
            Event::Maintenance { text } | Event::ContextCompacted { text } => {
                format!("[context] {text}")
            }
            Event::Reasoning
            | Event::Working
            | Event::Streaming { .. }
            | Event::ToolChanged { .. }
            | Event::RecoveryFinished
            | Event::BackendFailure { .. }
            | Event::RequestDiscarded
            | Event::Accepted { .. }
            | Event::UserQuestion { .. }
            | Event::Context(_)
            | Event::Generated { .. } => return Ok(()),
        };
        self.status_line(&text)
    }
}

fn clean(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub(crate) fn collaboration_line(event: &crate::json::Value) -> String {
    let text = |key| {
        event
            .get(key)
            .and_then(crate::json::Value::as_str)
            .unwrap_or("")
    };
    let label = if text("id").is_empty() {
        "AGENTS".to_owned()
    } else {
        event
            .get("number")
            .and_then(crate::json::Value::as_usize)
            .filter(|number| *number > 0)
            .map_or_else(|| text("id").to_owned(), |number| format!("AGENT {number}"))
    };
    clean(&format!("[{label}: {}] {}", text("title"), text("summary")))
}

pub(crate) fn restored_process_line(event: &crate::json::Value) -> String {
    let field = |key| {
        event
            .get(key)
            .and_then(crate::json::Value::as_str)
            .unwrap_or("")
    };
    clean(&format!(
        "[restored process: {}] {} · {}",
        crate::events::tool_summary("process", event),
        field("command"),
        field("process_id")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Value;
    #[test]
    fn tool_results_cannot_emit_control_sequences_in_plain_status() {
        let mut output = Vec::new();
        let mut status = Vec::new();
        Console::new(&mut output, &mut status)
            .emit(Event::ToolFinished {
                id: "web-result".into(),
                name: "web".into(),
                summary: "Done\x1b]52;fixture\x07".into(),
                result: crate::json::Value::object([]),
            })
            .unwrap();
        assert!(!status.contains(&0x1b));
        assert!(!status.contains(&7));
    }
    #[test]
    fn collaborator_calls_show_actions_and_numbered_identity() {
        let (mut output, mut status) = (Vec::new(), Vec::new());
        let mut console = Console::new(&mut output, &mut status);
        console
            .emit(Event::ToolStarted {
                id: "call".into(),
                name: "agent".into(),
                arguments: Value::object([
                    ("action", Value::string("inspect")),
                    ("id", Value::string("a2")),
                    ("display_number", Value::number(1)),
                ]),
            })
            .unwrap();
        assert_eq!(
            String::from_utf8(status).unwrap(),
            "[tool: agent] inspect AGENT 1\n"
        );
    }

    #[test]
    fn collaboration_receipt_uses_displayed_number() {
        let event = Value::object([
            ("id", Value::string("a3")),
            ("number", Value::number(1)),
            ("title", Value::string("Review")),
            ("summary", Value::string("Returned")),
        ]);
        assert_eq!(collaboration_line(&event), "[AGENT 1: Review] Returned");
    }

    #[test]
    fn a_restored_monitor_batch_shows_its_count_and_latest_clean_message() {
        let event = Value::object([
            ("type", Value::string("process_update")),
            ("process_id", Value::string("process-1")),
            ("command", Value::string("watch-board")),
            ("count", Value::number(2)),
            ("stdout", Value::string("Card added\nCard\x1b moved")),
        ]);
        assert_eq!(
            restored_process_line(&event),
            "[restored process: 2 updates · Card  moved] watch-board · process-1"
        );
    }

    #[test]
    fn overlapping_finishes_name_their_targets_in_completion_order() {
        let (mut output, mut status) = (Vec::new(), Vec::new());
        let mut console = Console::new(&mut output, &mut status);
        let start = |id: &str, path: &str| Event::ToolStarted {
            id: id.into(),
            name: "read".into(),
            arguments: Value::object([
                ("path", Value::string(path)),
                ("description", Value::string(path)),
            ]),
        };
        let finish = |id: &str| Event::ToolFinished {
            id: id.into(),
            name: "read".into(),
            summary: "9 lines".into(),
            result: Value::object([]),
        };
        console.emit(start("a", "src/a.rs")).unwrap();
        console.emit(start("b", "src/b.rs")).unwrap();
        console.emit(finish("b")).unwrap();
        console.emit(finish("a")).unwrap();
        console.emit(start("c", "src/c.rs")).unwrap();
        console.emit(finish("c")).unwrap();
        drop(console);
        assert_eq!(
            String::from_utf8(status).unwrap(),
            "[tool: read] src/a.rs\n[tool: read] src/b.rs\n[read: 9 lines] src/b.rs\n[read: 9 lines] src/a.rs\n[tool: read] src/c.rs\n[read: 9 lines]\n"
        );
    }

    #[test]
    fn explicit_parallel_and_new_turn_reset_keep_receipts_unambiguous() {
        let (mut output, mut status) = (Vec::new(), Vec::new());
        let mut console = Console::new(&mut output, &mut status);
        console
            .emit(Event::ToolStarted {
                id: "first".into(),
                name: "read".into(),
                arguments: Value::object([
                    ("path", Value::string("src/first.rs")),
                    ("description", Value::string("First\nsource")),
                    ("execution", Value::string("parallel")),
                ]),
            })
            .unwrap();
        console
            .emit(Event::ToolFinished {
                id: "first".into(),
                name: "read".into(),
                summary: "done".into(),
                result: Value::object([]),
            })
            .unwrap();
        console
            .emit(Event::ToolStarted {
                id: "unclosed".into(),
                name: "read".into(),
                arguments: Value::object([("path", Value::string("old.rs"))]),
            })
            .unwrap();
        console.emit(Event::Preparing).unwrap();
        console
            .emit(Event::ToolStarted {
                id: "next".into(),
                name: "read".into(),
                arguments: Value::object([
                    ("path", Value::string("new.rs")),
                    ("description", Value::string("New source")),
                ]),
            })
            .unwrap();
        console
            .emit(Event::ToolFinished {
                id: "next".into(),
                name: "read".into(),
                summary: "done".into(),
                result: Value::object([]),
            })
            .unwrap();
        drop(console);
        assert_eq!(
            String::from_utf8(status).unwrap(),
            "[tool: read] First source\n[read: done] First source\n[tool: read] old.rs (from line 1, up to 200 lines)\n[tool: read] New source\n[read: done]\n"
        );
    }
}
