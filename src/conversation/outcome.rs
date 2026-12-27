//! A valid tool receipt can report an unsuccessful operation. Dependencies
//! require success; provider replay keeps the recorded error flag.
use crate::json::Value;

enum Failure {
    /// The tool call itself failed, including a failed command or file edit.
    Call,
    /// The call reported an unsuccessful or unconfirmed operation. For example,
    /// a successful process poll can report a nonzero exit code.
    Operation,
}

fn failure(tool: &str, result: &Value) -> Option<Failure> {
    if result.get("error").is_some()
        || (tool == "edit"
            && result
                .get("files")
                .and_then(Value::as_array)
                .is_some_and(|files| files.iter().any(|file| file.get("error").is_some())))
    {
        return Some(Failure::Call);
    }

    let command = matches!(tool, "bash" | "exec");
    let command_or_process = command || tool == "process";
    let status = result.get("status").and_then(Value::as_str);
    let failed_exit = match result.get("exit_code") {
        Some(Value::Number(code)) => code != "0",
        // Unix signals leave no exit code. Pending processes omit the field;
        // a foreground command has no status, unlike a process report.
        Some(Value::Null) => {
            (command && status.is_none()) || (command_or_process && status == Some("exited"))
        }
        _ => false,
    };
    let unsuccessful = failed_exit
        || result.get("timed_out") == Some(&Value::Bool(true))
        || result.get("cancelled") == Some(&Value::Bool(true))
        || (command_or_process && status == Some("timed_out"));
    let expected = if tool == "ask_user" {
        "answered"
    } else {
        "completed"
    };
    // Stopping a process can be the requested action, unlike a stopped command.
    if command && (unsuccessful || status == Some("stopped")) {
        Some(Failure::Call)
    } else if unsuccessful
        || result
            .get("outcome")
            .is_some_and(|v| v.as_str() != Some(expected))
    {
        Some(Failure::Operation)
    } else {
        None
    }
}

/// Dependencies require a finished operation, not just a successful query or
/// launch. A requested stop can succeed, but polling a stopped command cannot.
pub(crate) fn succeeded(tool: &str, arguments: &Value, result: &Value) -> bool {
    if failure(tool, result).is_some()
        || ["yielded", "wait_cancelled"]
            .iter()
            .any(|key| result.get(key) == Some(&Value::Bool(true)))
    {
        return false;
    }
    let status = result.get("status").and_then(Value::as_str);
    let action = arguments.get("action").and_then(Value::as_str);
    // An incomplete page can just mean there is another page. Check errors
    // even when the diagnostics themselves did not fit in the preview.
    let no_errors = || {
        result
            .get("errors_count")
            .is_none_or(|count| count.as_usize() == Some(0))
    };
    match tool {
        "list" | "search" => no_errors(),
        "web" => {
            no_errors()
                && !result
                    .get("status")
                    .and_then(Value::as_usize)
                    .is_some_and(|status| status >= 400)
        }
        "agent" if action == Some("wait") => result
            .get("records")
            .and_then(Value::as_array)
            .is_some_and(|records| {
                !records.is_empty()
                    && records.iter().all(|record| {
                        record.get("state").and_then(Value::as_str) == Some("returned")
                    })
            }),
        "bash" | "exec" => {
            result.get("exit_code").and_then(Value::as_usize) == Some(0)
                && matches!(status, None | Some("exited"))
        }
        "process" => match status {
            Some("stopped") => action == Some("stop"),
            Some("exited") => result.get("exit_code").and_then(Value::as_usize) == Some(0),
            None => true,
            _ => false,
        },
        _ => true,
    }
}

/// A successful process query may still report a failed operation.
pub(crate) fn is_error(tool: &str, result: &Value) -> bool {
    matches!(failure(tool, result), Some(Failure::Call))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn waiting_requires_every_selected_collaborator_to_return_successfully() {
        let wait = json::parse(r#"{"action":"wait"}"#).unwrap();
        let all = json::parse(r#"{"records":[{"state":"returned"}],"timed_out":false}"#).unwrap();
        let busy = json::parse(r#"{"records":[{"state":"returned"}],"timed_out":true}"#).unwrap();
        let failed =
            json::parse(r#"{"records":[{"state":"returned"},{"state":"failed"}]}"#).unwrap();
        assert!(succeeded("agent", &wait, &all));
        assert!(!succeeded("agent", &wait, &busy));
        assert!(!succeeded("agent", &wait, &failed));
        assert!(!is_error("agent", &failed));
        let list = json::parse(r#"{"action":"list"}"#).unwrap();
        assert!(succeeded("agent", &list, &failed));
    }

    #[test]
    fn provider_errors_and_successful_dependencies_are_distinct() {
        // Provider error, confirmed success.
        const CONTINUE: (bool, bool) = (false, true);
        const INCOMPLETE: (bool, bool) = (false, false);
        const CALL_FAILED: (bool, bool) = (true, false);
        for (tool, raw, expected) in [
            ("read", r#"{"truncated":true}"#, CONTINUE),
            ("web", r#"{"status":503}"#, INCOMPLETE),
            ("web", r#"{"complete":true,"errors_count":1}"#, INCOMPLETE),
            ("list", r#"{"errors_count":1,"errors":[]}"#, INCOMPLETE),
            ("search", r#"{"complete":false,"errors_count":0}"#, CONTINUE),
            ("ask_user", r#"{"outcome":"answered"}"#, CONTINUE),
            ("ask_user", r#"{"outcome":"dismissed"}"#, INCOMPLETE),
            ("write", r#"{"outcome":"answered"}"#, INCOMPLETE),
            ("read", r#"{"error":"missing"}"#, CALL_FAILED),
            (
                "edit",
                r#"{"files":[{}, {"error":"missing"}]}"#,
                CALL_FAILED,
            ),
            ("write", r#"{"outcome":"completed"}"#, CONTINUE),
            ("write", r#"{"outcome":"unknown"}"#, INCOMPLETE),
            (
                "write",
                r#"{"outcome":"unavailable","error":"refused"}"#,
                CALL_FAILED,
            ),
            ("bash", r#"{"exit_code":0,"timed_out":false}"#, CONTINUE),
            ("bash", r#"{"exit_code":1}"#, CALL_FAILED),
            ("exec", r#"{"exit_code":null}"#, CALL_FAILED),
            (
                "exec",
                r#"{"status":"exited","exit_code":null}"#,
                CALL_FAILED,
            ),
            (
                "exec",
                r#"{"exit_code":null,"cancelled":true}"#,
                CALL_FAILED,
            ),
            ("exec", r#"{"timed_out":true}"#, CALL_FAILED),
            ("bash", r#"{"status":"stopped"}"#, CALL_FAILED),
            ("exec", r#"{"status":"stopped"}"#, CALL_FAILED),
            ("process", r#"{"status":"stopped"}"#, INCOMPLETE),
            ("process", r#"{"status":"running"}"#, INCOMPLETE),
            ("process", r#"{"status":"exited","exit_code":0}"#, CONTINUE),
            (
                "process",
                r#"{"status":"exited","exit_code":1}"#,
                INCOMPLETE,
            ),
            (
                "process",
                r#"{"status":"exited","exit_code":null}"#,
                INCOMPLETE,
            ),
            (
                "process",
                r#"{"outcome":"unknown","error":"lost"}"#,
                CALL_FAILED,
            ),
            ("process", r#"{"status":"timed_out"}"#, INCOMPLETE),
            (
                "process",
                r#"{"status":"exited","exit_code":0,"wait_cancelled":true}"#,
                INCOMPLETE,
            ),
            ("bash", r#"{"status":"running","yielded":true}"#, INCOMPLETE),
            ("exec", r#"{"status":"running"}"#, INCOMPLETE),
        ] {
            let result = json::parse(raw).unwrap();
            assert_eq!(
                (
                    is_error(tool, &result),
                    succeeded(tool, &Value::object([]), &result)
                ),
                expected,
                "{tool}: {raw}"
            );
        }
        assert!(succeeded(
            "process",
            &json::parse(r#"{"action":"stop"}"#).unwrap(),
            &json::parse(r#"{"status":"stopped"}"#).unwrap()
        ));
    }
}
