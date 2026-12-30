//! A valid tool receipt can report an unsuccessful operation. Provider replay
//! keeps the recorded error flag.
use crate::json::Value;

fn is_call_failure(tool: &str, result: &Value) -> bool {
    if result.get("error").is_some() {
        return true;
    }

    if tool != "execute" {
        return false;
    }
    let status = result.get("status").and_then(Value::as_str);
    let failed_exit = match result.get("root_exit_code") {
        Some(Value::Number(code)) => code != "0",
        None => status == Some("completed"),
        _ => false,
    };
    failed_exit || matches!(status, Some("cancelled" | "unknown" | "start_failed"))
}

/// A successful process query may still report a failed operation.
pub(crate) fn is_error(tool: &str, result: &Value) -> bool {
    is_call_failure(tool, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn provider_errors_distinguish_call_failures_from_status_reports() {
        for (tool, raw, expected) in [
            ("read", r#"{"truncated":true}"#, false),
            ("web", r#"{"status":503}"#, false),
            ("web", r#"{"complete":true,"errors_count":1}"#, false),
            ("list", r#"{"errors_count":1,"errors":[]}"#, false),
            ("search", r#"{"complete":false,"errors_count":0}"#, false),
            ("read", r#"{"error":"missing"}"#, true),
            ("edit", r#"{"status":"edited","applied":1}"#, false),
            ("edit", r#"{"status":"unchanged","applied":0}"#, false),
            (
                "edit",
                r#"{"error":"edit 1: old text was not found"}"#,
                true,
            ),
            ("write", r#"{"status":"created","bytes":12}"#, false),
            ("write", r#"{"status":"unchanged","bytes":12}"#, false),
            ("write", r#"{"outcome":"completed"}"#, false),
            ("write", r#"{"outcome":"unknown"}"#, false),
            (
                "write",
                r#"{"outcome":"unavailable","error":"refused"}"#,
                true,
            ),
            (
                "execute",
                r#"{"status":"completed","root_exit_code":0}"#,
                false,
            ),
            (
                "execute",
                r#"{"status":"completed","root_exit_code":1}"#,
                true,
            ),
            ("execute", r#"{"status":"completed"}"#, true),
            ("execute", r#"{"status":"cancelled"}"#, true),
            ("execute", r#"{"status":"unknown"}"#, true),
            ("execute", r#"{"status":"running"}"#, false),
            ("process", r#"{"status":"cancelled"}"#, false),
            ("process", r#"{"status":"running"}"#, false),
            (
                "process",
                r#"{"status":"completed","root_exit_code":0}"#,
                false,
            ),
            (
                "process",
                r#"{"status":"completed","root_exit_code":1}"#,
                false,
            ),
            ("process", r#"{"status":"unknown","error":"lost"}"#, true),
            (
                "agent",
                r#"{"records":[{"state":"returned"},{"state":"failed"}]}"#,
                false,
            ),
        ] {
            let result = json::parse(raw).unwrap();
            assert_eq!(is_error(tool, &result), expected, "{tool}: {raw}");
        }
    }
}
