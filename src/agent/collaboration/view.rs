//! The collaborator view the main model receives from the agent tool. Session
//! events keep complete records for restore and display; the model gets state,
//! the report and short evidence lines, so a return never floods its context.
//! A collaborator's full work stays in its own conversation.

use crate::json::Value;

const FILES: usize = 40;
const CHECKS: usize = 12;
const TOOLS: usize = 12;
const UPDATES: usize = 3;
const LINE: usize = 160;
const TEXT: usize = 1500;

/// Maps an agent tool result to the model view. `inspect` adds recent work.
pub(super) fn result(action: &str, id: Option<&str>, value: Value) -> Value {
    if action == "inspect" {
        return record(&value, true);
    }
    let Value::Object(mut fields) = value else {
        return value;
    };
    for internal in ["after_message", "sequence", "in_call", "in_turn"] {
        fields.remove(internal);
    }
    if let Some(Value::Array(records)) = fields.get("records") {
        // A receipt for one collaborator (review, stop) carries every record;
        // only the addressed one belongs to this call.
        let compact = records
            .iter()
            .filter(|item| id.is_none_or(|id| item.get("id").and_then(Value::as_str) == Some(id)))
            .map(|item| record(item, false))
            .collect();
        fields.insert("records".into(), Value::Array(compact));
    }
    Value::Object(fields)
}

/// State, report and evidence of one collaborator, with bounded lists.
pub(super) fn record(record: &Value, detail: bool) -> Value {
    let mut view = Vec::new();
    for key in [
        "id",
        "number",
        "title",
        "state",
        "sent_version",
        "received_version",
        "activity",
        "reviewed",
        "error",
        "report",
    ] {
        if let Some(value) = record.get(key).filter(|value| **value != Value::Null) {
            view.push((key, value.clone()));
        }
    }
    if record
        .get("pending_instruction")
        .is_some_and(|value| *value != Value::Null)
    {
        view.push(("assignment_pending", Value::Bool(true)));
    }
    let list = |key| record.get(key).and_then(Value::as_array).unwrap_or(&[]);
    for (source, key, total) in [
        ("reported_files", "reported_files", "reported_files_total"),
        ("files", "recorded_edits", "recorded_edits_total"),
        ("checks", "executed_checks", "executed_checks_total"),
    ] {
        let values = list(source);
        let shown = if source == "checks" {
            &values[values.len().saturating_sub(CHECKS)..]
        } else {
            &values[..values.len().min(FILES)]
        };
        view.push((key, Value::Array(shown.to_vec())));
        if values.len() > shown.len() {
            view.push((total, Value::number(values.len())));
        }
    }
    let tools = list("tools");
    view.push(("tool_calls", Value::number(tools.len())));
    let updates = list("updates");
    let has_report = record
        .get("report")
        .is_some_and(|report| *report != Value::Null);
    let shown_updates = if detail {
        UPDATES
    } else {
        usize::from(!has_report)
    };
    if shown_updates > 0 && !updates.is_empty() {
        view.push((
            "updates",
            Value::Array(
                updates[updates.len().saturating_sub(shown_updates)..]
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|text| Value::string(clip(text, TEXT)))
                    .collect(),
            ),
        ));
    }
    if detail {
        if let Some(text) = record.get("instructions").and_then(Value::as_str) {
            view.push(("instructions", Value::string(clip(text, TEXT))));
        }
        view.push((
            "recent_tools",
            Value::Array(
                tools[tools.len().saturating_sub(TOOLS)..]
                    .iter()
                    .map(|tool| Value::string(tool_line(tool)))
                    .collect(),
            ),
        ));
    }
    Value::Object(
        view.into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// One line per tool call: name, target and the summary recorded when it
/// finished, or its state until then, so a timed-out or partly failed call
/// never reads as a success.
fn tool_line(tool: &Value) -> String {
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
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        LINE,
    )
}

fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut clipped = text.chars().take(limit).collect::<String>();
    clipped.push('…');
    clipped
}

#[cfg(test)]
mod tests;
