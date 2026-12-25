//! Interpret tool receipts without changing them. Recording an error and
//! stopping an ordered sequence are different decisions.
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
    // Stopping a process can be the requested action, unlike a stopped command.
    if command && (unsuccessful || status == Some("stopped")) {
        Some(Failure::Call)
    } else if unsuccessful
        || result
            .get("outcome")
            .is_some_and(|value| value.as_str() != Some("completed"))
    {
        Some(Failure::Operation)
    } else {
        None
    }
}

/// Dependencies require a finished operation, not just a successful query or
/// launch. A requested stop can succeed, but polling a stopped command cannot.
pub(crate) fn succeeded(call: &super::ToolCall, result: &Value) -> bool {
    if failure(&call.name, result).is_some()
        || ["yielded", "moved_to_background", "wait_cancelled"]
            .iter()
            .any(|key| result.get(key) == Some(&Value::Bool(true)))
    {
        return false;
    }
    let status = result.get("status").and_then(Value::as_str);
    match call.name.as_str() {
        "bash" | "exec" => {
            result.get("exit_code").and_then(Value::as_usize) == Some(0)
                && matches!(status, None | Some("exited"))
        }
        "process" => match status {
            Some("stopped") => crate::json::parse(&call.arguments)
                .is_ok_and(|args| args.get("action").and_then(Value::as_str) == Some("stop")),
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
    use crate::{conversation::ToolCall, json};
    #[test]
    fn provider_errors_and_successful_dependencies_are_distinct() {
        // Provider error, confirmed success.
        const CONTINUE: (bool, bool) = (false, true);
        const INCOMPLETE: (bool, bool) = (false, false);
        const CALL_FAILED: (bool, bool) = (true, false);
        for (tool, raw, expected) in [
            ("read", r#"{"truncated":true}"#, CONTINUE),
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
            (
                "process",
                r#"{"status":"running","moved_to_background":true}"#,
                INCOMPLETE,
            ),
            (
                "process",
                r#"{"status":"timed_out","moved_to_background":true}"#,
                INCOMPLETE,
            ),
            ("bash", r#"{"status":"running","yielded":true}"#, INCOMPLETE),
            ("exec", r#"{"status":"running"}"#, INCOMPLETE),
        ] {
            let result = json::parse(raw).unwrap();
            let call = ToolCall {
                id: "s1".into(),
                name: tool.into(),
                arguments: "{}".into(),
            };

            assert_eq!(
                (is_error(tool, &result), succeeded(&call, &result)),
                expected,
                "{tool}: {raw}"
            );
        }
        let stop = ToolCall {
            id: "stop".into(),
            name: "process".into(),
            arguments: r#"{"action":"stop"}"#.into(),
        };
        assert!(succeeded(
            &stop,
            &json::parse(r#"{"status":"stopped"}"#).unwrap()
        ));
    }
}
