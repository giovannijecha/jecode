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
                for key in ["text", "key", "cols", "rows", "notify"] {
                    properties.remove(key);
                }
                "Observe existing processes. list returns IDs, status and output refs; poll reads unread output for process_id, optionally waiting up to wait_ms. output_mode:tail skips to the newest unread bytes. Read saved refs for earlier bytes. Empty output does not prove readiness."
            }
            "web" => {
                properties.remove("body");
                properties.insert("method".into(), choices(&["GET", "HEAD"]));
                "Consult online sources over HTTP(S). fetch or download a url with GET or HEAD and no body. crawl: GET only, urls and optional path_prefix (/docs/) or resume via crawl_id. Search pages_path with pattern *.txt. Both headers and URLs can transmit information."
            }
            "agent" => "Delegate analysis in this project only when requested or justified by independent work. Collaborators use the same mode. Verify reports before review with id, report_version and note. Only stop or close idle collaborators without active processes, including close:true on review.",
            _ => unreachable!(),
        };
        *field(tool, "description") = Value::string(description);
        true
    });
}

pub(super) fn describe_steps(steps: &mut Value) {
    *field(steps, "description") = Value::string(
        "Run prepared calls in order under the current mode. Failure or moving a wait to the background leaves later steps not_run; per-file read errors do not. No nesting. Read media separately.",
    );
}
