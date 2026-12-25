use super::ToolCall;
use crate::json::{self, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Batch {
    Automatic,
    Declared,
}

const MAX_PARALLEL_CALLS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Schedule {
    Group(Batch),
    Serial,
    AfterSuccess,
}

/// The first call has already been classified. Never merge automatic reads
/// with explicitly independent calls or dispatch a repeated ID in one wave.
pub(super) fn wave_size(calls: &[ToolCall], kind: Batch) -> usize {
    let mut count = 1;
    for call in &calls[1..calls.len().min(MAX_PARALLEL_CALLS)] {
        if calls[..count].iter().any(|other| other.id == call.id)
            || schedule(call) != Ok(Schedule::Group(kind))
        {
            break;
        }
        count += 1;
    }
    count
}

pub(super) fn schedule(call: &ToolCall) -> Result<Schedule, String> {
    let args = json::parse(&call.arguments)?;
    let option = crate::tools::execution_option(&call.name, &args)?;
    // These references need agent state that direct tool workers do not have.
    let local = call.name == "read"
        && args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| p.starts_with("history:") || p.starts_with("skill:"));
    Ok(match option {
        Some("after_success") => Schedule::AfterSuccess,
        Some("parallel") if !local => Schedule::Group(Batch::Declared),
        None if !local && automatic(call, &args) => Schedule::Group(Batch::Automatic),
        _ => Schedule::Serial,
    })
}

fn automatic(call: &ToolCall, arguments: &Value) -> bool {
    let action = arguments.get("action").and_then(Value::as_str);
    match call.name.as_str() {
        "list" | "search" => true,
        "read" => arguments.get("path").and_then(Value::as_str).is_some(),
        "process" => action == Some("list"),
        "web" => {
            let method = arguments
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET");
            matches!(action, Some("fetch" | "download"))
                && matches!(method, "GET" | "HEAD")
                && arguments.get("body").is_none()
        }
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn parallel_call(call: &ToolCall) -> bool {
    matches!(schedule(call), Ok(Schedule::Group(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(id: usize, policy: Option<&str>) -> ToolCall {
        let mut args = Value::object([("path", Value::string("file"))]);
        if let Some(value) = policy
            && let Value::Object(fields) = &mut args
        {
            fields.insert("execution".into(), Value::string(value));
        }
        ToolCall {
            id: id.to_string(),
            name: "read".into(),
            arguments: args.encode(),
        }
    }

    #[test]
    fn mixed_waves_are_bounded_by_policy_size_and_duplicate_ids() {
        let mut calls: Vec<_> = (0..10)
            .map(|i| {
                read(
                    i,
                    match i {
                        2 | 3 => Some("parallel"),
                        4 => Some("serial"),
                        _ => None,
                    },
                )
            })
            .collect();
        assert_eq!(wave_size(&calls, Batch::Automatic), 2);
        assert_eq!(wave_size(&calls[2..], Batch::Declared), 2);
        assert_eq!(schedule(&calls[4]), Ok(Schedule::Serial));
        assert_eq!(wave_size(&calls[5..], Batch::Automatic), 4);
        assert_eq!(wave_size(&calls[9..], Batch::Automatic), 1);
        calls[7].id = calls[5].id.clone();
        assert_eq!(wave_size(&calls[5..], Batch::Automatic), 2);
    }

    #[test]
    fn only_eligible_calls_can_join_workers() {
        for name in ["agent", "todo_list", "ask_user", "steps"] {
            let mut call = read(0, Some("parallel"));
            call.name = name.into();
            assert!(schedule(&call).is_err());
        }
        for path in ["history:requests", "skill:example"] {
            let mut call = read(0, Some("parallel"));
            call.arguments = call.arguments.replace("file", path);
            assert_eq!(schedule(&call), Ok(Schedule::Serial));
        }
    }
}
