use super::Agent;
use crate::json::Value;

impl Agent {
    pub(super) fn temporary_instructions(&self) -> String {
        let mut instructions = self.tools.temporary_instructions();
        if !instructions.is_empty()
            && let Some(event) = self.events.lock().unwrap().iter().rev().find(|event| {
                event.get("type").and_then(Value::as_str) == Some("temporary_cleanup")
            })
        {
            let boundary = event
                .get("after_message")
                .and_then(Value::as_usize)
                .unwrap_or(0);
            let result = event.get("result").and_then(Value::as_str).unwrap_or("");
            let cleanup = Value::object([
                ("after_message", Value::number(boundary)),
                ("result", Value::string(result)),
                ("current_inventory", Value::string("not_scanned")),
            ]);
            instructions.push_str(&format!(
                "\nNative temporary cleanup:\n{}",
                cleanup.encode()
            ));
        }
        instructions
    }
    #[cfg(test)]
    pub(crate) fn temporary_path(&self) -> std::path::PathBuf {
        crate::scratch::environment_path(&self.tools.temporary().unwrap().ensure().unwrap())
    }
}

#[cfg(test)]
mod tests;
