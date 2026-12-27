use super::ToolCall;
use crate::json::{self, Value};

const MAX_PARALLEL_CALLS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Schedule {
    Parallel,
    Serial,
}

/// A response keeps its original calls for replay. Only the current wave and
/// at most one lookahead need decoded arguments. Never snapshot permissions.
pub(super) struct Prepared<'a> {
    pub call: &'a ToolCall,
    pub arguments: Value,
    schedule: Result<Schedule, String>,
}

impl<'a> Prepared<'a> {
    pub fn parallel(&self) -> Result<bool, &str> {
        match &self.schedule {
            Ok(Schedule::Parallel) => Ok(true),
            Ok(Schedule::Serial) => Ok(false),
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
/// Duplicate IDs split a physical wave.
pub(super) fn fill_wave<'a>(
    wave: &mut Vec<Prepared<'a>>,
    pending: &mut std::iter::Peekable<impl Iterator<Item = Prepared<'a>>>,
) {
    while wave.len() < MAX_PARALLEL_CALLS {
        let Some(next) = pending.next_if(|next| {
            next.schedule == Ok(Schedule::Parallel)
                && !wave.iter().any(|other| other.call.id == next.call.id)
        }) else {
            break;
        };
        wave.push(next);
    }
}

fn schedule(call: &ToolCall, args: &Value) -> Result<Schedule, String> {
    crate::tools::validate_call(&call.name, args)?;
    // These references need agent state that direct tool workers do not have.
    let agent_owned_read =
        call.name == "read" && crate::tools::AgentReference::from_args(args).is_some();
    Ok(if !agent_owned_read && automatic(call, args) {
        Schedule::Parallel
    } else {
        Schedule::Serial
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
    matches!(Prepared::new(call).schedule, Ok(Schedule::Parallel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(id: usize) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            name: "read".into(),
            arguments: Value::object([("path", Value::string("file"))]).encode(),
        }
    }

    fn wave_size(calls: &[ToolCall]) -> usize {
        let mut pending = calls.iter().map(Prepared::new).peekable();
        let mut wave = vec![pending.next().unwrap()];
        fill_wave(&mut wave, &mut pending);
        wave.len()
    }

    #[test]
    fn lookahead_keeps_the_rejected_input_and_stops_at_the_wave_limit() {
        let mut calls: Vec<_> = (0..7).map(read).collect();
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
        fill_wave(&mut wave, &mut pending);
        assert_eq!(decoded.get(), 4);
        wave.clear();
        wave.push(pending.next().unwrap());
        fill_wave(&mut wave, &mut pending);
        assert_eq!(wave.len(), 1);
        assert_eq!(decoded.get(), 6);
        assert!(pending.next().unwrap().parallel().is_err());
        assert_eq!(decoded.get(), 6);
    }

    #[test]
    fn duplicate_ids_split_waves_and_retired_execution_args_are_rejected() {
        let calls = [read(1), read(1), read(2)];
        assert_eq!(wave_size(&calls), 1);
        let retired = ToolCall {
            id: "r1".into(),
            name: "read".into(),
            arguments: r#"{"path":"a","execution":"parallel"}"#.into(),
        };
        assert!(Prepared::new(&retired).parallel().is_err());
        let steps = ToolCall {
            id: "s1".into(),
            name: "steps".into(),
            arguments: "{}".into(),
        };
        assert!(Prepared::new(&steps).parallel().is_err());
    }
}
