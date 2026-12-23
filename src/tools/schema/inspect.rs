//! Narrow nested actions as well as top-level tools. Built once per role.
use super::{Mode, Value};
use std::collections::BTreeMap;

fn object(value: &mut Value) -> &mut BTreeMap<String, Value> {
    let Value::Object(fields) = value else {
        unreachable!("invalid built-in tool schema")
    };
    fields
}

fn field<'a>(value: &'a mut Value, key: &str) -> &'a mut Value {
    object(value)
        .get_mut(key)
        .expect("missing built-in tool field")
}

fn choices(items: &[&str]) -> Value {
    Value::object([
        ("type", Value::string("string")),
        (
            "enum",
            Value::Array(items.iter().copied().map(Value::string).collect()),
        ),
    ])
}

pub(super) fn limit(tools: &mut Vec<Value>) {
    tools.retain_mut(|tool| {
        let name = tool.get("name").and_then(Value::as_str).unwrap().to_owned();
        let Some(actions) = Mode::Inspect.actions(&name) else {
            return Mode::Inspect.offers(&name);
        };
        let properties = object(field(field(tool, "parameters"), "properties"));
        properties.insert("action".into(), choices(actions));
        let description = match name.as_str() {
            "process" => {
                for key in ["text", "key", "cols", "rows"] {
                    properties.remove(key);
                }
                "Observe existing processes. list returns IDs, status and output refs; poll reads unread output for process_id, optionally waiting up to wait_ms. Empty output does not prove readiness. Read saved refs for earlier bytes."
            }
            "web" => {
                properties.remove("body");
                properties.insert("method".into(), choices(&["GET", "HEAD"]));
                "Consult online sources over HTTP(S). fetch or download a url with GET or HEAD and no body. crawl uses GET only: start with urls or resume with crawl_id. Results include temporary paths for read. Both headers and URLs can transmit information."
            }
            "agent" => {
                properties.remove("paths");
                properties.remove("expected_review_token");
                let task = field(properties.get_mut("tasks").unwrap(), "items");
                *field(field(task, "properties"), "workspace") = choices(&["shared"]);
                "Delegate analysis in the shared project only when requested or justified by independent work. Collaborators use the same mode. Review returned work before recording review with id, report_version and note; Only stop or close idle shared collaborators with no active processes. Isolated collaborators are observation-only."
            }
            _ => unreachable!(),
        };
        *field(tool, "description") = Value::string(description);
        true
    });
}

pub(super) fn describe_steps(steps: &mut Value) {
    *field(steps, "description") = Value::string(
        "Run several tools in order, for example read then search. Each step uses the current mode. Failure stops later steps. Call ask_user, goal and media reads separately. Do not nest steps.",
    );
}
