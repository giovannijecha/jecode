use super::Agent;
#[cfg(test)]
use crate::backend::ToolCall;
use crate::{
    context,
    json::{self, Value},
    tools::AgentReference,
};

const LONG_RESULT_LINES: usize = 200;

fn render_tool_content(message: &Value) -> String {
    let content = message.get("content").and_then(Value::as_str).unwrap_or("");
    json::parse(content).map_or_else(|_| content.to_owned(), |value| value.pretty())
}

fn request_index(messages: &[Value], returned: &std::collections::BTreeSet<usize>) -> String {
    let mut entries = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        if returned.contains(&index) {
            continue;
        }
        match message.get("role").and_then(Value::as_str) {
            Some("user") => {
                entries.push(format!(
                    "history:{index} — user request:\n{}\n",
                    crate::attachments::user_text(message)
                ));
            }
            Some("tool") => {
                let lines = render_tool_content(message).lines().count();
                if lines >= LONG_RESULT_LINES {
                    let source = context::source::record(messages, index);
                    let entry = match source.get("tool").and_then(Value::as_str) {
                        Some(tool) => {
                            format!("history:{index} — tool result ({tool}, {lines} lines)\n")
                        }
                        None => format!("history:{index} — tool result ({lines} lines)\n"),
                    };
                    entries.push(entry);
                }
            }
            _ => {}
        }
    }
    entries.join("\n")
}

impl Agent {
    #[cfg(test)]
    pub(super) fn execute_tool(&self, call: &ToolCall) -> Value {
        match crate::tools::parse_test_arguments(&call.name, &call.arguments) {
            Ok(args) => {
                self.execute_tool_with_change(&call.name, &args, self.modes.current())
                    .result
            }
            Err(error) => Value::object([("error", Value::string(error))]),
        }
    }

    pub(super) fn execute_tool_with_change(
        &self,
        name: &str,
        args: &Value,
        mode: crate::mode::Mode,
    ) -> crate::tools::Execution {
        let direct = || {
            self.tools
                .execute_parsed(mode, name, args, &self.cancellation)
        };
        let result = match name {
            "agent" => self.agent_tool(args),
            "read" => match AgentReference::from_args(args) {
                Some(AgentReference::History(path)) => self.read_history(path, args),
                Some(AgentReference::Skill(path)) => {
                    self.skills
                        .read(path, args, &self.cancellation, &self.redactor)
                }
                None => return direct(),
            },
            _ => return direct(),
        };
        crate::tools::Execution {
            result: result.unwrap_or_else(|error| Value::object([("error", Value::string(error))])),
            change: None,
        }
    }

    fn read_history(&self, path: &str, arguments: &Value) -> Result<Value, String> {
        let messages = self.messages.lock().unwrap();
        let mut source = None;
        let text = if path == "history:memory" {
            self.context.summary.trim().to_owned()
        } else if path == "history:processes" {
            process_history(&messages, &self.events.lock().unwrap())
        } else if path == "history:requests" {
            request_index(&messages, &self.context.returned)
        } else {
            let id = path.strip_prefix("history:").unwrap();
            if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(
                    "history: requires a zero-based message index, requests, memory or processes"
                        .into(),
                );
            }
            let index: usize = id.parse().map_err(|_| "Invalid history message index")?;
            if self.context.returned.contains(&index) {
                return Err("History message was withdrawn to the composer".into());
            }
            let message = messages.get(index).ok_or_else(|| {
                if messages.is_empty() {
                    "History message does not exist in this session".to_owned()
                } else {
                    format!(
                        "History message does not exist in this session; current range history:0 through history:{}",
                        messages.len() - 1
                    )
                }
            })?;
            source = Some(context::source::record(&messages, index));
            if message.get("role").and_then(Value::as_str) == Some("user") {
                crate::attachments::user_text(message)
            } else if message.get("role").and_then(Value::as_str) == Some("tool") {
                render_tool_content(message)
            } else {
                crate::conversation::history(message).pretty()
            }
        };
        drop(messages);
        let mut page =
            crate::tools::read_text_page(&text, arguments, &self.cancellation, &self.redactor)?;
        if let Value::Object(fields) = &mut page {
            fields.insert("history_reference".into(), Value::string(path));
            if let Some(source) = source {
                // The existing alias identifies the tool call, not its user request.
                if let Some(call) = source.get("call_history").and_then(Value::as_str) {
                    fields.insert("request_history_reference".into(), Value::string(call));
                }
                fields.insert("source".into(), source);
            }
        }
        Ok(self.redactor.value(&page))
    }
}

/// Latest recorded observation per process, in first-seen order.
/// Consolidates both archived `execute`/`process` tool results and runtime
/// lifecycle events so short foreground commands and `poll`/`stop` outcomes
/// appear alongside background completion notices.
fn process_history(messages: &[Value], events: &[Value]) -> String {
    let mut entries: Vec<(usize, usize, Value)> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let Some((_, call)) = context::source::originating_call(messages, index) else {
            continue;
        };
        if !matches!(
            call.get("name").and_then(Value::as_str),
            Some("execute" | "process")
        ) {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_str) else {
            continue;
        };
        let Ok(parsed) = json::parse(content) else {
            continue;
        };
        // Listing a finished job acknowledges it, so there may be no event.
        let observations = parsed
            .get("processes")
            .and_then(Value::as_array)
            .unwrap_or_else(|| std::slice::from_ref(&parsed));
        for observation in observations {
            if let Some(record) = tool_process_record(observation, call) {
                entries.push((index + 1, 0, record));
            }
        }
    }
    for (index, event) in events.iter().enumerate() {
        if !matches!(
            event.get("type").and_then(Value::as_str),
            Some("process_finished" | "process_root_exited")
        ) {
            continue;
        }
        let after = event
            .get("after_message")
            .and_then(Value::as_usize)
            .unwrap_or(messages.len());
        entries.push((after, index + 1, event.clone()));
    }
    entries.sort_by_key(|(after, order, _)| (*after, *order));

    let mut positions = std::collections::BTreeMap::new();
    let mut latest: Vec<Value> = Vec::new();
    for (_, _, mut entry) in entries {
        let Some(id) = entry.get("process_id").and_then(Value::as_str) else {
            latest.push(entry);
            continue;
        };
        let pos = *positions.entry(id.to_owned()).or_insert(latest.len());
        let Some(previous) = latest.get_mut(pos) else {
            latest.push(entry);
            continue;
        };
        // A delayed root notice must not undo completion. A poll can omit
        // the original command, but still describes the same saved streams.
        if is_terminal_process(previous) && !is_terminal_process(&entry) {
            std::mem::swap(previous, &mut entry);
        }
        if let Value::Object(fields) = &mut entry {
            for key in ["command", "stdout_file", "stderr_file"] {
                // A list label may be shorter than the original execute label.
                if (key == "command" || !fields.contains_key(key))
                    && let Some(value) = previous.get(key)
                {
                    fields.insert(key.into(), value.clone());
                }
            }
        }
        *previous = entry;
    }
    latest
        .iter()
        .map(Value::encode)
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_terminal_process(entry: &Value) -> bool {
    matches!(
        entry.get("status").and_then(Value::as_str),
        Some("completed" | "cancelled" | "unknown")
    )
}

fn tool_process_record(parsed: &Value, call: &Value) -> Option<Value> {
    let id = parsed.get("process_id")?.as_str()?;
    let status = parsed.get("status")?.as_str()?;
    let mut fields = vec![
        ("process_id".to_string(), Value::string(id)),
        ("status".to_string(), Value::string(status)),
    ];
    if call.get("name")?.as_str()? == "execute"
        && let Some(arguments) = call.get("arguments").and_then(Value::as_str)
        && let Ok(arguments) = json::parse(arguments)
    {
        fields.push((
            "command".into(),
            Value::string(crate::tools::execute::label(&arguments)),
        ));
    }
    for key in ["command", "root_exit_code", "root_process", "error"] {
        if let Some(value) = parsed.get(key) {
            fields.push((key.into(), value.clone()));
        }
    }
    for stream in ["stdout", "stderr"] {
        if let Some(reference) = parsed
            .get(stream)
            .and_then(|value| value.get("reference"))
            .or_else(|| parsed.get(&format!("{stream}_reference")))
        {
            fields.push((format!("{stream}_file"), reference.clone()));
        }
    }
    Some(Value::entries(fields))
}
