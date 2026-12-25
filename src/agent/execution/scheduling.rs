use super::ToolCall;
use crate::json::{self, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Batch {
    Automatic,
    Declared,
}

const MAX_PARALLEL_CALLS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Schedule {
    Group(Batch),
    Serial,
    AfterSuccess,
}

/// A response keeps its original calls for replay. Only the current wave and
/// at most one lookahead need decoded arguments. Never snapshot permissions.
pub(super) struct Prepared<'a> {
    pub call: &'a ToolCall,
    pub arguments: Value,
    schedule: Result<Schedule, String>,
}

impl<'a> Prepared<'a> {
    /// A failed prerequisite only skips this call; it does not change the
    /// order or eligibility of later, independent calls.
    pub fn group(&self, succeeded: bool) -> Result<Option<Batch>, &str> {
        match &self.schedule {
            Ok(Schedule::Group(kind)) => Ok(Some(*kind)),
            Ok(Schedule::AfterSuccess) if !succeeded => {
                Err("No successful preceding operation or group in this response")
            }
            Ok(_) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn new(call: &'a ToolCall) -> Self {
        let arguments = match json::parse(&call.arguments) {
            Ok(value) => value,
            Err(error) => {
                return Self {
                    call,
                    arguments: Value::string(&call.arguments),
                    schedule: Err(error),
                };
            }
        };
        let schedule = schedule(call, &arguments);
        Self {
            call,
            arguments,
            schedule,
        }
    }
}

/// Look ahead without decoding the first call of the next wave again.
/// Duplicate IDs split a physical wave, not the logical dependency group.
pub(super) fn fill_wave<'a>(
    wave: &mut Vec<Prepared<'a>>,
    pending: &mut std::iter::Peekable<impl Iterator<Item = Prepared<'a>>>,
    kind: Batch,
) {
    while wave.len() < MAX_PARALLEL_CALLS {
        let Some(next) = pending.next_if(|next| {
            next.schedule == Ok(Schedule::Group(kind))
                && !wave.iter().any(|other| other.call.id == next.call.id)
        }) else {
            break;
        };
        wave.push(next);
    }
}

fn schedule(call: &ToolCall, args: &Value) -> Result<Schedule, String> {
    let option = crate::tools::execution_option(&call.name, args)?;
    // These references need agent state that direct tool workers do not have.
    let local = call.name == "read"
        && args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| p.starts_with("history:") || p.starts_with("skill:"));
    Ok(match option {
        Some("after_success") => Schedule::AfterSuccess,
        Some("parallel") if !local => Schedule::Group(Batch::Declared),
        None if !local && automatic(call, args) => Schedule::Group(Batch::Automatic),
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
    matches!(Prepared::new(call).schedule, Ok(Schedule::Group(_)))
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

    fn wave_size(calls: &[ToolCall], kind: Batch) -> usize {
        let mut pending = calls.iter().map(Prepared::new).peekable();
        let mut wave = vec![pending.next().unwrap()];
        fill_wave(&mut wave, &mut pending, kind);
        wave.len()
    }

    #[test]
    fn lookahead_keeps_the_rejected_input_and_stops_at_the_wave_limit() {
        let mut calls: Vec<_> = (0..7).map(|id| read(id, None)).collect();
        calls[5].arguments = "{invalid".into();
        let decoded = std::cell::Cell::new(0);
        let mut pending = calls
            .iter()
            .map(|call| {
                decoded.set(decoded.get() + 1);
                Prepared::new(call)
            })
            .peekable();
        let mut wave = vec![pending.next().unwrap()];
        fill_wave(&mut wave, &mut pending, Batch::Automatic);
        assert_eq!(decoded.get(), 4);
        wave.clear();
        wave.push(pending.next().unwrap());
        fill_wave(&mut wave, &mut pending, Batch::Automatic);
        assert_eq!(wave.len(), 1);
        assert_eq!(decoded.get(), 6);
        let bad = pending.next().unwrap();
        assert!(bad.group(true).is_err());
        assert_eq!(bad.arguments, Value::string("{invalid"));
        assert_eq!(decoded.get(), 6, "lookahead must not decode a call twice");
        assert_eq!(pending.next().unwrap().call.id, "6");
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
        assert_eq!(Prepared::new(&calls[4]).schedule, Ok(Schedule::Serial));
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
            assert!(Prepared::new(&call).schedule.is_err());
        }
        for path in ["history:requests", "skill:example"] {
            let mut call = read(0, Some("parallel"));
            call.arguments = call.arguments.replace("file", path);
            assert_eq!(Prepared::new(&call).schedule, Ok(Schedule::Serial));
        }
    }
}
