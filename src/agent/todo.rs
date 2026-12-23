use super::Agent;
use crate::{json::Value, todo::Plan};

impl Agent {
    /// The current plan from successful, durable tool results in this conversation.
    pub fn todo_plan(&self) -> Option<Plan> {
        self.chain
            .as_ref()
            .and_then(super::steps::Chain::plan)
            .or_else(|| crate::todo::latest(&self.messages.lock().unwrap()))
    }

    pub(super) fn todo_tool(&self, arguments: &Value) -> Result<Value, String> {
        match arguments.get("action").and_then(Value::as_str) {
            Some("get") => Ok(self.todo_plan().unwrap_or_else(Plan::empty).value()),
            Some("set") => {
                let previous = self.todo_plan();
                Ok(Plan::set(arguments, previous.as_ref())?.value())
            }
            Some("update") => {
                let plan = self
                    .todo_plan()
                    .ok_or("Create a plan with set before using update")?;
                Ok(plan.update(arguments)?.value())
            }
            _ => Err("action must be get, set or update".into()),
        }
    }
}

#[cfg(test)]
mod tests;
