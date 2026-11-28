use crate::{
    context::Context,
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};

/// Reports already delivered by a collaborator receipt in the visible window.
pub(super) fn in_tool_results(context: &Context, messages: &[Value]) -> BTreeSet<String> {
    let mut calls = BTreeMap::new();
    let mut reports = BTreeSet::new();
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
                    add_reports(&receipt, &mut reports);
                } else if let Some(steps) = receipt.get("steps").and_then(Value::as_array) {
                    for step in steps {
                        if step.get("tool").and_then(Value::as_str) == Some("agent")
                            && let Some(result) = step.get("result")
                        {
                            add_reports(result, &mut reports);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    reports
}

fn add_reports(receipt: &Value, reports: &mut BTreeSet<String>) {
    let records = receipt
        .get("records")
        .and_then(Value::as_array)
        .unwrap_or_else(|| std::slice::from_ref(receipt));
    reports.extend(
        records
            .iter()
            .filter_map(crate::agent::environment::collaboration_report)
            .map(|(_, entry)| entry),
    );
}
