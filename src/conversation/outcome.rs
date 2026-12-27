//! A valid tool receipt can report an unsuccessful operation. Provider replay
//! keeps the recorded error flag.
use crate::json::Value;

fn is_call_failure(tool: &str, result: &Value) -> bool {
    if result.get("error").is_some()
        || (tool == "edit"
            && result
                .get("files")
                .and_then(Value::as_array)
                .is_some_and(|files| files.iter().any(|file| file.get("error").is_some())))
    {
        return true;
    }

    let command = matches!(tool, "bash" | "exec");
    if !command {
        return false;
    }
    let status = result.get("status").and_then(Value::as_str);
    let failed_exit = match result.get("exit_code") {
        Some(Value::Number(code)) => code != "0",
        // Unix signals leave no exit code. Pending processes omit the field;
        // a foreground command has no status, unlike a process report.
        Some(Value::Null) => status.is_none() || status == Some("exited"),
        _ => false,
    };
    failed_exit
        || result.get("timed_out") == Some(&Value::Bool(true))
        || result.get("cancelled") == Some(&Value::Bool(true))
        || matches!(status, Some("timed_out" | "stopped"))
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
            ("edit", r#"{"files":[{}, {"error":"missing"}]}"#, true),
            ("write", r#"{"outcome":"completed"}"#, false),
            ("write", r#"{"outcome":"unknown"}"#, false),
            (
                "write",
                r#"{"outcome":"unavailable","error":"refused"}"#,
                true,
            ),
            ("bash", r#"{"exit_code":0,"timed_out":false}"#, false),
            ("bash", r#"{"exit_code":1}"#, true),
            ("exec", r#"{"exit_code":null}"#, true),
            ("exec", r#"{"status":"exited","exit_code":null}"#, true),
            ("exec", r#"{"exit_code":null,"cancelled":true}"#, true),
            ("exec", r#"{"timed_out":true}"#, true),
            ("bash", r#"{"status":"stopped"}"#, true),
            ("exec", r#"{"status":"stopped"}"#, true),
            ("process", r#"{"status":"stopped"}"#, false),
            ("process", r#"{"status":"running"}"#, false),
            ("process", r#"{"status":"exited","exit_code":0}"#, false),
            ("process", r#"{"status":"exited","exit_code":1}"#, false),
            ("process", r#"{"status":"exited","exit_code":null}"#, false),
            ("process", r#"{"outcome":"unknown","error":"lost"}"#, true),
            ("process", r#"{"status":"timed_out"}"#, false),
            ("bash", r#"{"status":"running","yielded":true}"#, false),
            ("exec", r#"{"status":"running"}"#, false),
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
