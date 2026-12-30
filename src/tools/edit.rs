use super::required_string;
use crate::json::Value;

/// Parses the edit tool's ordered replacements.
pub(crate) fn steps(arguments: &Value) -> Result<Vec<(&str, &str)>, String> {
    match arguments.get("edits") {
        Some(Value::Array(items)) if !items.is_empty() => items.iter().map(step).collect(),
        Some(Value::Array(_)) => Err("edits must contain at least one replacement".into()),
        _ => Err("edits must be an array".into()),
    }
}

fn step(arguments: &Value) -> Result<(&str, &str), String> {
    let old = required_string(arguments, "old_text")?;
    let new = required_string(arguments, "new_text")?;
    if old.is_empty() {
        return Err("old_text must not be empty; use write to replace the whole file".into());
    }
    if new.contains('\0') {
        return Err("File content must be UTF-8 text without NUL bytes".into());
    }
    Ok((old, new))
}
