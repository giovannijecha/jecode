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

/// Yielding or releasing a wait stops the sequence without implying failure.
/// A running receipt from an explicit wait alone does not stop it.
pub(super) fn blocks_sequence(tool: &str, result: &Value) -> bool {
    failure(tool, result).is_some()
        || result.get("yielded") == Some(&Value::Bool(true))
        || result.get("moved_to_background") == Some(&Value::Bool(true))
}

/// Mark new tool messages for history and providers. A sequence reports failures
/// of executed operations, not skipped entries or a wait that simply ended.
pub(super) fn is_error(tool: &str, result: &Value) -> bool {
    if matches!(failure(tool, result), Some(Failure::Call)) {
        return true;
    }
    tool == "steps"
        && result
            .get("steps")
            .and_then(Value::as_array)
            .is_some_and(|steps| {
                steps.iter().any(|entry| {
                    entry
                        .get("tool")
                        .and_then(Value::as_str)
                        .zip(entry.get("result"))
                        .is_some_and(|(name, receipt)| failure(name, receipt).is_some())
                })
            })
}
