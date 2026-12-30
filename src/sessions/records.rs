use super::{Document, document::string};
use crate::{
    conversation::ToolCall,
    events::tool_summary,
    json::{self, Value},
};
use std::collections::{BTreeSet, HashMap};

pub enum Record {
    Collaboration {
        event: Value,
    },
    /// A process's outcome reached the conversation, independently of model delivery.
    ProcessFinished {
        event: Value,
    },
    /// A root exit observed while its supervised boundary remained active.
    ProcessRootExited {
        event: Value,
    },
    TurnStart,
    Text {
        role: String,
        text: String,
    },
    Tool {
        id: String,
        name: String,
        arguments: Value,
        summary: String,
        result: Value,
    },
    Local {
        command: String,
        result: String,
    },
}

impl Document {
    pub fn records(&self) -> Vec<Record> {
        let mut records = Vec::new();
        let mut events = vec![Vec::new(); self.messages.len() + 1];
        for event in &self.events {
            if let Some(bucket) = event
                .get("after_message")
                .and_then(Value::as_usize)
                .and_then(|index| events.get_mut(index))
            {
                bucket.push(event);
            }
        }
        let mut calls = HashMap::new();
        let mut display_numbers = HashMap::new();
        for (index, events) in events.into_iter().enumerate() {
            for event in events {
                if hidden(event, index, &self.context.returned) {
                    continue;
                }
                if event.get("type").and_then(Value::as_str) == Some("collaboration")
                    && let Some(records) = event.get("records").and_then(Value::as_array)
                {
                    for record in records {
                        if let (Some(id), Some(number)) = (
                            record.get("id").and_then(Value::as_str),
                            record.get("number").and_then(Value::as_usize),
                        ) && number > 0
                        {
                            display_numbers.insert(id.to_owned(), number);
                        }
                    }
                }
                append_event(&mut records, event);
            }
            let Some(message) = self.messages.get(index) else {
                break;
            };
            if self.context.returned.contains(&index) {
                continue;
            }
            let role = string(message, "role").unwrap();
            if matches!(role, "user" | "assistant") {
                let text = message.get("content").and_then(Value::as_str).unwrap_or("");
                if !text.trim().is_empty() {
                    records.push(Record::Text {
                        role: role.into(),
                        text: text.into(),
                    });
                }
            }
            if let Some(batch) = message.get("tool_calls").and_then(Value::as_array) {
                for call in batch {
                    let call = ToolCall::parse(call).unwrap();
                    calls.insert(call.id.clone(), call);
                }
            }
            if role == "tool" {
                let id = string(message, "tool_call_id").unwrap();
                let call = calls.remove(id).unwrap();
                let name = call.name.as_str();
                let arguments = call.arguments.as_str();
                let mut arguments =
                    json::parse(arguments).unwrap_or_else(|_| Value::string(arguments));
                numbered(name, &mut arguments, &display_numbers);
                let result = json::parse(string(message, "content").unwrap()).unwrap();
                records.push(Record::Tool {
                    id: id.into(),
                    name: name.into(),
                    arguments,
                    summary: tool_summary(name, &result),
                    result,
                });
            }
        }
        records
    }
}

/// An agent card shows the number saved with its collaborator, never the model's.
fn numbered(name: &str, arguments: &mut Value, numbers: &HashMap<String, usize>) {
    if name != "agent" {
        return;
    }
    let Value::Object(fields) = arguments else {
        return;
    };
    fields.remove("display_number");
    let number = fields
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| numbers.get(id));
    if let Some(number) = number {
        fields.insert("display_number".into(), Value::number(*number));
    }
}

fn hidden(event: &Value, index: usize, returned: &BTreeSet<usize>) -> bool {
    let returned_turn = || {
        index
            .checked_sub(1)
            .is_some_and(|last| returned.contains(&last))
    };
    match event.get("type").and_then(Value::as_str) {
        Some("turn_start") => returned.contains(&index),
        Some("turn_error") => returned_turn(),
        Some("local_command")
            if matches!(
                event.get("command").and_then(Value::as_str),
                Some("Context compaction")
            ) =>
        {
            returned_turn()
        }
        _ => false,
    }
}

fn append_event(records: &mut Vec<Record>, event: &Value) {
    match event.get("type").and_then(Value::as_str) {
        Some("collaboration") => records.push(Record::Collaboration {
            event: event.clone(),
        }),
        Some("process_finished") => records.push(Record::ProcessFinished {
            event: event.clone(),
        }),
        Some("process_root_exited") => records.push(Record::ProcessRootExited {
            event: event.clone(),
        }),
        Some("turn_start") => records.push(Record::TurnStart),
        Some("local_command") => records.push(Record::Local {
            command: string(event, "command").unwrap().into(),
            result: string(event, "result").unwrap().into(),
        }),
        Some("turn_error") => {
            let partial = string(event, "partial_text").unwrap();
            if !partial.trim().is_empty() {
                records.push(Record::Text {
                    role: "assistant".into(),
                    text: partial.into(),
                });
                records.push(Record::Text {
                    role: "warning".into(),
                    text: "Partial response · incomplete".into(),
                });
            }
            records.push(Record::Text {
                role: event
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("error")
                    .into(),
                text: string(event, "error").unwrap().into(),
            });
        }
        // File changes stay in the journal and are read on demand by `agent diff`.
        _ => {}
    }
}

#[cfg(test)]
mod tests;
