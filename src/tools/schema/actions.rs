//! Applicability for the action fields that a flat tool schema cannot express.
//! Handlers still check required fields, combinations and value constraints.

pub(in crate::tools) fn accepts(tool: &str, action: &str, field: &str) -> bool {
    match (tool, field) {
        ("process", "process_id") => action != "list",
        ("process", "text" | "key") => action == "write",
        ("process", "cols" | "rows") => action == "resize",
        ("process", "wait_ms") => matches!(action, "poll" | "write" | "resize" | "interrupt"),
        ("process", "output_limit_bytes" | "output_mode") => {
            matches!(action, "poll" | "stop" | "write" | "resize" | "interrupt")
        }
        ("web", "url") => matches!(action, "fetch" | "download"),
        ("web", "urls" | "crawl_id" | "max_pages" | "max_depth" | "same_origin") => {
            action == "crawl"
        }
        ("browser", "browser_id") => action != "open",
        ("browser", "tab_id") => !matches!(action, "open" | "tabs" | "stop"),
        ("browser", "url") => matches!(action, "open" | "navigate"),
        ("browser", "visible" | "profile") => action == "open",
        ("browser", "width" | "height") => matches!(action, "open" | "screenshot"),
        ("browser", "selector") => matches!(action, "click" | "fill" | "press" | "type" | "wait"),
        ("browser", "text") => matches!(action, "fill" | "type" | "wait"),
        ("browser", "key" | "modifiers") => action == "press",
        ("browser", "expression") => action == "evaluate",
        ("browser", "method" | "params") => action == "cdp",
        ("browser", "x" | "y" | "delta_y") => action == "scroll",
        ("browser", "filter" | "limit" | "cursor") => action == "logs",
        ("browser", "timeout_ms") => !matches!(
            action,
            "open" | "tabs" | "navigate" | "snapshot" | "close" | "stop"
        ),
        ("agent", "id") => !matches!(action, "create" | "list"),
        ("agent", "tasks") => action == "create",
        ("agent", "instructions" | "context") => action == "update",
        ("agent", "timeout_ms") => action == "wait",
        ("agent", "note" | "report_version") => action == "review",
        ("agent", "path" | "offset" | "limit") => action == "diff",
        ("todo_list", "title" | "tasks") => action != "get",
        _ => true,
    }
}
