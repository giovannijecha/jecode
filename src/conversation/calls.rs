//! Executable tool calls in the stored conversation.

use crate::json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

impl ToolCall {
    /// Jecode's provider-neutral stored form.
    pub fn value(&self) -> Value {
        Value::object([
            ("id", Value::string(&self.id)),
            ("name", Value::string(&self.name)),
            ("arguments", Value::string(&self.arguments)),
        ])
    }

    /// Classify only new messages. Recovery uses already redacted receipts;
    /// replay keeps the recorded flag so signed request prefixes stay identical.
    pub(crate) fn result_message(
        &self,
        result: &Value,
        redactor: Option<&crate::redact::Redactor>,
    ) -> Value {
        let content = match redactor {
            Some(redactor) => redactor.value(result).encode(),
            None => result.encode(),
        };
        self.message(content, super::outcome::is_error(&self.name, result))
    }

    /// A pending receipt is already masked. Older checkpoints have only the result.
    pub(crate) fn recovered_message(&self, receipt: &Value) -> Value {
        let result = receipt.get("result").expect("validated batch receipt");
        match receipt.get("failed") {
            Some(Value::Bool(failed)) => self.message(result.encode(), *failed),
            _ => self.result_message(result, None),
        }
    }

    fn message(&self, content: String, failed: bool) -> Value {
        let mut message = Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(&self.id)),
            ("content", Value::string(content)),
        ]);
        if failed && let Value::Object(fields) = &mut message {
            fields.insert("is_error".into(), Value::Bool(true));
        }
        message
    }

    /// Reads Jecode's provider-neutral stored form.
    pub fn parse(value: &Value) -> Result<Self, String> {
        if value.get("function").is_some() {
            return Err("Unsupported stored tool call shape".into());
        }
        let id = field(value, "id")?;
        if id.is_empty() {
            return Err("Tool call id cannot be empty".into());
        }
        Ok(Self {
            id: id.into(),
            name: field(value, "name")?.into(),
            arguments: field(value, "arguments")?.into(),
        })
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Tool call {name} must be a string"))
}
