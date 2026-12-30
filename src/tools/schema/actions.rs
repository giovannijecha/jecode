//! Applicability for the action fields that a flat tool schema cannot express.
//! Handlers still check required fields, combinations and value constraints.

pub(in crate::tools) fn accepts(tool: &str, action: &str, field: &str) -> bool {
    match (tool, field) {
        ("process", "process_id") => action != "list",
        ("process", "wait_ms") => action == "poll",
        ("web", "url" | "body") => matches!(action, "fetch" | "download"),
        (
            "web",
            "urls" | "crawl_id" | "path_prefix" | "max_pages" | "max_depth" | "same_origin",
        ) => action == "crawl",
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
        ("agent", "note" | "report_version" | "close") => action == "review",
        ("agent", "path" | "offset" | "limit") => action == "diff",
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::accepts;

    #[test]
    fn action_specific_fields_are_gated_before_dispatch() {
        assert!(accepts("process", "poll", "wait_ms"));
        assert!(!accepts("process", "list", "wait_ms"));
        assert!(!accepts("process", "stop", "wait_ms"));
        assert!(accepts("process", "stop", "process_id"));
        assert!(!accepts("process", "list", "process_id"));
        assert!(accepts("web", "crawl", "path_prefix"));
        assert!(!accepts("web", "fetch", "path_prefix"));
        assert!(accepts("web", "fetch", "body"));
        assert!(!accepts("web", "crawl", "body"));
        assert!(accepts("agent", "review", "close"));
        assert!(!accepts("agent", "list", "close"));
    }
}
