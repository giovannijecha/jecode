use super::Agent;
#[cfg(test)]
use crate::backend::ToolCall;
use crate::{
    context,
    json::{self, Value},
};

impl Agent {
    #[cfg(test)]
    pub(super) fn execute_tool(&self, call: &ToolCall) -> Value {
        match json::parse(&call.arguments).and_then(|args| {
            crate::tools::execution_option(&call.name, &args)?;
            Ok(args)
        }) {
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
            "todo_list" => self.todo_tool(args),
            "read" if args.get("paths").is_none() => match args.get("path").and_then(Value::as_str)
            {
                Some(path) if path.starts_with("history:") => self.read_history(path, args),
                Some(path) if path.starts_with("skill:") => {
                    self.skills.read(path, args, &self.cancellation)
                }
                _ => return direct(),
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
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|event| {
                    matches!(
                        event.get("type").and_then(Value::as_str),
                        Some("process_finished" | "process_root_exited")
                    )
                })
                .map(Value::encode)
                .collect::<Vec<_>>()
                .join("\n")
        } else if path == "history:requests" {
            messages
                .iter()
                .enumerate()
                .filter(|(index, _)| !self.context.returned.contains(index))
                .filter(|(_, message)| message.get("role").and_then(Value::as_str) == Some("user"))
                .map(|(index, message)| {
                    format!(
                        "history:{index} — user request:\n{}\n",
                        crate::attachments::user_text(message)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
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
            let message = messages
                .get(index)
                .ok_or("History message does not exist in this session")?;
            source = Some(context::source::record(&messages, index));
            if message.get("role").and_then(Value::as_str) == Some("user") {
                crate::attachments::user_text(message)
            } else if message.get("role").and_then(Value::as_str) == Some("tool") {
                let content = message.get("content").and_then(Value::as_str).unwrap_or("");
                json::parse(content).map_or_else(|_| content.to_owned(), |value| value.pretty())
            } else {
                crate::conversation::history(message).pretty()
            }
        };
        drop(messages);
        let mut page =
            crate::tools::read_text_page(&self.redact(&text), arguments, &self.cancellation)?;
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
