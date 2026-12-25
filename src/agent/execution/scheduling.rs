use super::ToolCall;
use crate::json::{self, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Batch {
    Automatic,
    Declared,
}

const MAX_PARALLEL_CALLS: usize = 4;

/// Only adjacent calls with distinct IDs and the same policy share a wave.
pub(super) fn next_batch(calls: &[ToolCall]) -> Option<(Batch, usize)> {
    let kind = mode(calls.first()?)?;
    let mut count = 1;
    for call in &calls[1..calls.len().min(MAX_PARALLEL_CALLS)] {
        if calls[..count].iter().any(|other| other.id == call.id) || mode(call) != Some(kind) {
            break;
        }
        count += 1;
    }
    (count > 1).then_some((kind, count))
}

fn mode(call: &ToolCall) -> Option<Batch> {
    if !crate::tools::supports_parallel(&call.name) {
        return None;
    }
    let arguments = json::parse(&call.arguments).ok()?;
    // History and skills use agent state that direct tool workers do not have.
    if call.name == "read"
        && arguments
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|path| path.starts_with("history:") || path.starts_with("skill:"))
    {
        return None;
    }
    match crate::tools::parallel(&arguments) {
        Ok(Some(true)) => Some(Batch::Declared),
        Ok(Some(false)) | Err(_) => None,
        Ok(None) if automatic(call, &arguments) => Some(Batch::Automatic),
        Ok(None) => None,
    }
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
    mode(call).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, parallel: Option<Value>, path: &str) -> ToolCall {
        let mut args = Value::object([("path", Value::string(path))]);
        if let Some(value) = parallel
            && let Value::Object(fields) = &mut args
        {
            fields.insert("parallel".into(), value);
        }
        ToolCall {
            id: "one".into(),
            name: name.into(),
            arguments: args.encode(),
        }
    }

    #[test]
    fn automatic_and_declared_reads_form_separate_bounded_waves() {
        let calls = [
            None,
            None,
            Some(true),
            Some(true),
            Some(false),
            None,
            None,
            None,
            None,
            None,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, flag)| ToolCall {
            id: index.to_string(),
            ..call("read", flag.map(Value::Bool), "file")
        })
        .collect::<Vec<_>>();
        assert_eq!(next_batch(&calls), Some((Batch::Automatic, 2)));
        assert_eq!(next_batch(&calls[2..]), Some((Batch::Declared, 2)));
        assert_eq!(next_batch(&calls[4..]), None);
        assert_eq!(next_batch(&calls[5..]), Some((Batch::Automatic, 4)));
        assert_eq!(next_batch(&calls[9..]), None);
    }

    #[test]
    fn repeated_id_ends_the_wave_before_the_duplicate() {
        let first = call("read", None, "a");
        let mut second = call("read", None, "b");
        second.id = "two".into();
        let calls = [first, second, call("read", None, "c")];
        assert_eq!(next_batch(&calls), Some((Batch::Automatic, 2)));
    }

    #[test]
    fn declarations_do_not_merge_with_automatic_reads_or_override_serial_references() {
        assert_eq!(mode(&call("write", None, "a")), None);
        assert_eq!(
            mode(&call("write", Some(Value::Bool(true)), "a")),
            Some(Batch::Declared)
        );
        assert_eq!(mode(&call("read", None, "a")), Some(Batch::Automatic));
        assert_eq!(
            mode(&call("read", Some(Value::Bool(true)), "a")),
            Some(Batch::Declared)
        );
        assert_eq!(mode(&call("read", Some(Value::Bool(false)), "a")), None);
        assert_eq!(mode(&call("read", Some(Value::string("true")), "a")), None);
        for name in ["agent", "todo_list", "ask_user", "steps"] {
            assert_eq!(mode(&call(name, Some(Value::Bool(true)), "a")), None);
        }
        for path in ["history:requests", "skill:example"] {
            assert_eq!(mode(&call("read", Some(Value::Bool(true)), path)), None);
        }
    }
}
