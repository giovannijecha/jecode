//! Narrow nested actions as well as top-level tools. Built once per role.
use super::{Mode, Value, choices};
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

pub(super) fn limit(tools: &mut Vec<Value>) {
    tools.retain_mut(|tool| {
        let name = tool.get("name").and_then(Value::as_str).unwrap().to_owned();
        let Some(actions) = Mode::Inspect.actions(&name) else {
            return Mode::Inspect.offers(&name);
        };
        let properties = object(field(field(tool, "parameters"), "properties"));
        properties.insert("action".into(), choices(actions));
        let description = match name.as_str() {
            "process" => "Observe existing processes. list returns IDs, status, root_exit_code and output references; poll waits up to wait_ms (default 0) and returns new unread output (bounded 8 KiB per stream). Use read/search on output: references for omitted bytes. Empty output does not prove readiness.",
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
