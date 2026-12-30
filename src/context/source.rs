use crate::{conversation::ToolCall, json::Value};

/// Describes where a history message came from: its role, the user request it
/// answers and, for tool results, the originating call.
pub fn record(messages: &[Value], index: usize) -> Value {
    let message = messages.get(index);
    let role = message
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("missing");
    let call = originating_call(messages, index);
    let origin = if role == "tool" {
        call.map(|(at, _)| at)
    } else {
        message.map(|_| index)
    };
    let request = origin.and_then(|at| {
        messages[..=at]
            .iter()
            .rposition(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    });
    let reference = |at| Value::string(format!("history:{at}"));
    Value::object([
        ("history", reference(index)),
        ("role", Value::string(role)),
        ("request_history", request.map_or(Value::Null, reference)),
        (
            "call_history",
            call.map_or(Value::Null, |(at, _)| reference(at)),
        ),
        (
            "tool",
            call.and_then(|(_, call)| ToolCall::parse(call).ok())
                .map_or(Value::Null, |call| Value::string(call.name)),
        ),
    ])
}

/// Resolve a result against the nearest preceding assistant call with its ID.
pub fn originating_call(messages: &[Value], index: usize) -> Option<(usize, &Value)> {
    let result = messages.get(index)?;
    if result.get("role")?.as_str()? != "tool" {
        return None;
    }
    let id = result.get("tool_call_id")?.as_str()?;
    messages[..index]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, message)| {
            if message.get("role")?.as_str()? != "assistant" {
                return None;
            }
            message
                .get("tool_calls")?
                .as_array()?
                .iter()
                .find(|call| call.get("id").and_then(Value::as_str) == Some(id))
                .map(|call| (at, call))
        })
}
