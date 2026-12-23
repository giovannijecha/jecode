//! Short evidence lines for the main agent and collaborator receipts.

use crate::json::Value;

const LINE: usize = 160;

/// One line per tool call: name, target and the summary recorded when it
/// finished, or its state until then, so a timed-out or partly failed call
/// never reads as a success.
pub(crate) fn tool_line(tool: &Value) -> String {
    let field = |key| tool.get(key).and_then(Value::as_str).unwrap_or("");
    let name = match field("name") {
        "" => "tool",
        name => name,
    };
    let target = tool
        .get("arguments")
        .map(|arguments| crate::events::target(name, arguments))
        .unwrap_or_default();
    let outcome = match field("text") {
        "" => field("state"),
        text => text,
    };
    clip(
        &format!("{name} {} → {outcome}", clip(&target, LINE / 2))
            .replace(char::is_control, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        LINE,
    )
}

pub(crate) fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
