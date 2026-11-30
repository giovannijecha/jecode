use crate::{
    context::Context,
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};

/// Reports already delivered by a collaborator receipt in the visible window.
pub(super) fn in_tool_results(context: &Context, messages: &[Value]) -> BTreeSet<String> {
    let mut reports = BTreeSet::new();
    visit_tool_records(context, messages, |record| {
        if let Some((_, entry)) = crate::agent::environment::collaboration_report(record) {
            reports.insert(entry);
        }
    });
    reports
}

/// Review acknowledges a report. Keep the complete text when it is new
/// to the current context, including when only a clipped preview remains.
pub(super) fn compact_review_receipt(context: &Context, messages: &[Value], receipt: &mut Value) {
    let Value::Object(fields) = receipt else {
        return;
    };
    let Some(Value::Array(records)) = fields.get_mut("records") else {
        return;
    };
    for record in records {
        if report_is_visible(context, messages, record)
            && let Value::Object(record) = record
            && let Some(Value::Object(report)) = record.get_mut("report")
        {
            report.remove("text");
            report.insert("already_delivered".into(), Value::Bool(true));
        }
    }
}

fn report_is_visible(context: &Context, messages: &[Value], record: &Value) -> bool {
    let Some(report) = record.get("report") else {
        return false;
    };
    let Some(text) = report.get("text").and_then(Value::as_str) else {
        return false;
    };
    let Some((marker, preview)) = crate::agent::environment::collaboration_report(record) else {
        return false;
    };
    let full_preview = preview.len() == marker.len() + 1 + text.len();
    if full_preview {
        let entry = format!("\n{preview}");
        if context.visible_states().any(|state| {
            !state.is_snapshot()
                && state.text.match_indices(&entry).any(|(start, _)| {
                    let tail = &state.text[start + entry.len()..];
                    tail.is_empty() || tail.starts_with('\n')
                })
        }) {
            return true;
        }
    }
    let mut found = false;
    visit_tool_records(context, messages, |previous| {
        found |= previous.get("id") == record.get("id") && previous.get("report") == Some(report);
    });
    found
}

fn visit_tool_records(context: &Context, messages: &[Value], mut visit: impl FnMut(&Value)) {
    let mut calls = BTreeMap::new();
    for (index, message) in messages.iter().enumerate().skip(context.from) {
        if context.returned.contains(&index) {
            continue;
        }
        match message.get("role").and_then(Value::as_str) {
            Some("assistant") => {
                let tool_calls = message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .unwrap_or(&[]);
                for call in tool_calls {
                    if let (Some(id), Some(name @ ("agent" | "steps"))) = (
                        call.get("id").and_then(Value::as_str),
                        call.get("name").and_then(Value::as_str),
                    ) {
                        calls.insert(id, name);
                    }
                }
            }
            Some("tool") => {
                let name = message
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .and_then(|id| calls.remove(id));
                let Some(name) = name else { continue };
                let Some(content) = message
                    .get("content")
                    .and_then(Value::as_str)
                    .filter(|value| value.contains("\"report\""))
                else {
                    continue;
                };
                let Ok(receipt) = json::parse(content) else {
                    continue;
                };
                if name == "agent" {
                    visit_records(&receipt, &mut visit);
                } else if let Some(steps) = receipt.get("steps").and_then(Value::as_array) {
                    for step in steps {
                        if step.get("tool").and_then(Value::as_str) == Some("agent")
                            && let Some(result) = step.get("result")
                        {
                            visit_records(result, &mut visit);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn visit_records(receipt: &Value, visit: &mut impl FnMut(&Value)) {
    let records = receipt
        .get("records")
        .and_then(Value::as_array)
        .unwrap_or_else(|| std::slice::from_ref(receipt));
    records.iter().for_each(visit);
}
