use crate::json::Value;

/// The operational target of this invocation.
pub fn target(name: &str, arguments: &Value) -> String {
    if name == "agent" {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("invalid action");
        if action == "create" {
            let count = arguments
                .get("tasks")
                .and_then(Value::as_array)
                .map_or(0, <[Value]>::len);
            return format!(
                "create {count} {}",
                if count == 1 {
                    "assignment"
                } else {
                    "assignments"
                }
            );
        }
        let id = arguments.get("id").and_then(Value::as_str).unwrap_or("");
        let label = arguments
            .get("display_number")
            .and_then(Value::as_usize)
            .filter(|number| *number > 0)
            .map_or_else(|| id.to_owned(), |number| format!("AGENT {number}"));
        return format!("{action} {label}").trim_end().into();
    }
    if name == "list" {
        return arguments
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or(".")
            .into();
    }
    if name == "search" {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("invalid arguments");
        let path = arguments.get("path").and_then(Value::as_str).unwrap_or(".");
        return format!("{query} in {path}");
    }
    if name == "web" || name == "browser" {
        let field = |key| arguments.get(key).and_then(Value::as_str).unwrap_or("");
        let action = field("action");
        let target = if name == "web" {
            if action == "crawl" {
                let urls = arguments
                    .get("urls")
                    .and_then(Value::as_array)
                    .unwrap_or(&[]);
                if let Some(first) = urls.first().and_then(Value::as_str) {
                    return if urls.len() == 1 {
                        format!("crawl {first}")
                    } else {
                        format!("crawl {first} (+{} URLs)", urls.len() - 1)
                    };
                }
                field("crawl_id")
            } else {
                field("url")
            }
        } else {
            match action {
                "open" | "navigate" => field("url"),
                "click" | "fill" | "type" | "wait" => field("selector"),
                "press" => field("key"),
                "evaluate" => field("expression"),
                "cdp" => field("method"),
                _ => field("tab_id"),
            }
        };
        return format!("{action} {target}").trim_end().into();
    }
    if name == "process" {
        let field = |key| arguments.get(key).and_then(Value::as_str).unwrap_or("");
        // A completion row names the command it reports, not a call.
        if !field("command").is_empty() {
            return field("command").into();
        }
        return format!("{} {}", field("action"), field("process_id"))
            .trim_end()
            .into();
    }
    if name == "execute" {
        return crate::tools::execute::label(arguments);
    }
    let path = arguments
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("invalid arguments");
    if name == "read" {
        let offset = arguments
            .get("offset")
            .and_then(Value::as_usize)
            .unwrap_or(1);
        let limit = arguments
            .get("limit")
            .and_then(Value::as_usize)
            .unwrap_or(200);
        return format!("{path} (from line {offset}, up to {limit} lines)");
    }
    path.into()
}
