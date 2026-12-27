use super::schema;
use crate::json::Value;

/// Check decoded arguments before scheduling or dispatch, including agent-owned tools.
/// Required values, types and other behavior remain with the tool handlers.
pub(crate) fn validate_call(name: &str, arguments: &Value) -> Result<(), String> {
    if name == "steps" {
        return Err(
            "The steps tool was removed. Send individual tool calls in the same response.".into(),
        );
    }
    let Value::Object(fields) = arguments else {
        return Err("Tool arguments must be a JSON object".into());
    };
    if arguments.get("parallel").is_some() {
        return Err("The parallel argument was removed. Eligible read-only calls run in parallel automatically.".into());
    }
    if arguments.get("execution").is_some() {
        return Err("The execution argument was removed. Eligible read-only calls run in parallel automatically and state-changing calls run in order.".into());
    }
    if name == "read" && arguments.get("paths").is_some() {
        return Err("Use one read per path. Send independent reads in the same response.".into());
    }
    if matches!(name, "bash" | "exec" | "process") && arguments.get("notify_prefix").is_some() {
        return Err("notify_prefix was removed; use notify with prefix instead".into());
    }
    if matches!(name, "exec" | "bash") && arguments.get("persistent").is_some() {
        return Err("The persistent option was removed; nothing was launched. Omit it to run in this conversation.".into());
    }
    let Some(parameters) = schema::parameters(name) else {
        return Ok(());
    };
    if let Some(key) = unknown_key(arguments, parameters) {
        let quoted = Value::string(key.strip_prefix('.').unwrap_or(&key)).encode();
        return Err(format!("Unknown argument {quoted} for {name}"));
    }
    if let Some(action) = arguments.get("action").and_then(Value::as_str)
        && parameters
            .get("properties")
            .and_then(|props| props.get("action"))
            .and_then(|spec| spec.get("enum"))
            .and_then(Value::as_array)
            .is_some_and(|actions| actions.iter().any(|entry| entry.as_str() == Some(action)))
        && let Some(key) = fields
            .keys()
            .find(|key| !schema::actions::accepts(name, action, key))
    {
        return Err(format!(
            "Argument {key:?} does not apply to {name} action {action:?}"
        ));
    }
    if name == "read"
        && arguments.get("encoding").is_some()
        && let Some(path) = arguments.get("path").and_then(Value::as_str)
        && !crate::output::is_reference(path)
    {
        return Err("encoding requires a single output: reference".into());
    }
    Ok(())
}

/// Only look for extra keys in closed objects. In particular, env, headers and
/// raw browser CDP parameters contain names supplied by the caller.
fn unknown_key(value: &Value, schema: &Value) -> Option<String> {
    match value {
        Value::Object(fields) => {
            let properties = schema.get("properties");
            let closed = schema.get("additionalProperties") == Some(&Value::Bool(false));
            if properties.is_none() && !closed {
                return None;
            }
            fields.iter().find_map(|(key, value)| {
                if let Some(property) = properties.and_then(|props| props.get(key)) {
                    unknown_key(value, property).map(|child| format!(".{key}{child}"))
                } else {
                    closed.then(|| format!(".{key}"))
                }
            })
        }
        Value::Array(values) => {
            let items = schema.get("items")?;
            values.iter().enumerate().find_map(|(index, item)| {
                unknown_key(item, items).map(|child| format!("[{index}]{child}"))
            })
        }
        _ => None,
    }
}
