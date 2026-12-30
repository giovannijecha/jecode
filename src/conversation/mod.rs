//! Stored conversation messages and their provider-owned extensions.
//!
//! The portable shape deliberately keeps the established message keys:
//! `role`, `content`, `tool_calls`, `tool_call_id`, `name`, and `attachments`.
//! Tool calls use flat `id`, `name`, and `arguments` fields. Attachments
//! remain local references beside user content. All other fields returned by
//! a backend are opaque and belong to the backend and model that produced them.
//! Old OpenRouter messages have no envelope; session loading tags a transient
//! request copy with the archived origin. Projection never changes storage.

use crate::json::Value;
use std::collections::BTreeMap;

mod calls;
pub(crate) mod outcome;
pub use calls::ToolCall;

const ENVELOPE: &str = "jecode_origin";
const CORE: &[&str] = &[
    "role",
    "content",
    "tool_calls",
    "tool_call_id",
    "name",
    "attachments",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub backend: String,
    pub model: String,
    pub account: Option<String>,
}

impl Origin {
    #[cfg(test)]
    pub fn new(backend: &str, model: &str) -> Self {
        Self::with_account(backend, model, None)
    }

    pub fn with_account(backend: &str, model: &str, account: Option<String>) -> Self {
        Self {
            backend: backend.into(),
            model: model.into(),
            account,
        }
    }

    pub fn value(&self) -> Value {
        let mut value = Value::object([
            ("backend", Value::string(&self.backend)),
            ("model", Value::string(&self.model)),
        ]);
        if let Some(account) = &self.account
            && let Value::Object(fields) = &mut value
        {
            fields.insert("account".into(), Value::string(account));
        }
        value
    }

    pub fn parse(value: &Value) -> Result<Self, String> {
        let field = |key| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|field| !field.trim().is_empty())
                .ok_or_else(|| format!("Conversation origin {key} is invalid"))
        };
        let account = match value.get("account") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|account| !account.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| "Conversation origin account is invalid".to_string())?,
            ),
        };
        Ok(Self::with_account(
            field("backend")?,
            field("model")?,
            account,
        ))
    }
}

pub fn has_origin(message: &Value) -> bool {
    message.get(ENVELOPE).is_some()
}

/// Durable accounting stays outside provider extras, so it never reaches the wire.
pub(crate) fn record_output_tokens(message: &mut Value, tokens: Option<usize>) {
    if let Some(tokens) = tokens
        && let Value::Object(fields) = message
        && let Some(Value::Object(origin)) = fields.get_mut(ENVELOPE)
    {
        origin.insert("output_tokens".into(), Value::number(tokens));
    }
}

/// Strips secret-bearing fields (`execute.env`) from a parsed tool argument
/// object before it is emitted in events or persisted.
pub(crate) fn sanitize_tool_arguments(name: &str, arguments: &mut Value) {
    if name == "execute"
        && let Value::Object(fields) = arguments
    {
        fields.remove("env");
    }
}

fn sanitize_arguments_json(name: &str, raw: &mut Value) {
    if name != "execute" {
        return;
    }
    let Some(text) = raw.as_str() else {
        return;
    };
    if let Ok(mut parsed) = crate::json::parse(text)
        && let Value::Object(fields) = &mut parsed
        && fields.remove("env").is_some()
    {
        *raw = Value::string(parsed.encode());
    }
}

fn sanitize_provider_items(container: &mut BTreeMap<String, Value>) {
    if let Some(Value::Array(items)) = container.get_mut("openai_items") {
        for item in items {
            if let Value::Object(fields) = item
                && fields.get("type").and_then(Value::as_str) == Some("function_call")
                && fields.get("name").and_then(Value::as_str) == Some("execute")
                && let Some(args) = fields.get_mut("arguments")
            {
                sanitize_arguments_json("execute", args);
            }
        }
    }
    if let Some(Value::Array(blocks)) = container.get_mut("anthropic_blocks") {
        for block in blocks {
            if let Value::Object(fields) = block
                && fields.get("type").and_then(Value::as_str) == Some("tool_use")
                && fields.get("name").and_then(Value::as_str) == Some("execute")
                && let Some(input) = fields.get_mut("input")
            {
                sanitize_tool_arguments("execute", input);
            }
        }
    }
    if let Some(Value::Array(native_calls)) = container.get_mut("jecode_native_tool_calls") {
        for call in native_calls {
            if let Value::Object(fields) = call
                && let Some(Value::Object(function)) = fields.get_mut("function")
                && function.get("name").and_then(Value::as_str) == Some("execute")
                && let Some(args) = function.get_mut("arguments")
            {
                sanitize_arguments_json("execute", args);
            }
        }
    }
}

/// Removes `execute.env` overrides from an assistant message's tool calls and
/// provider-native replay items before storing or checkpointing it in history.
pub(crate) fn sanitize_for_history(message: &mut Value) {
    let Value::Object(fields) = message else {
        return;
    };
    if let Some(Value::Array(calls)) = fields.get_mut("tool_calls") {
        for call in calls {
            let Value::Object(call_fields) = call else {
                continue;
            };
            if let Some(name) = call_fields.get("name").and_then(Value::as_str) {
                let name = name.to_owned();
                if let Some(args) = call_fields.get_mut("arguments") {
                    sanitize_arguments_json(&name, args);
                }
            }
            if let Some(Value::Object(function)) = call_fields.get_mut("function")
                && let Some(name) = function.get("name").and_then(Value::as_str)
            {
                let name = name.to_owned();
                if let Some(args) = function.get_mut("arguments") {
                    sanitize_arguments_json(&name, args);
                }
            }
        }
    }
    sanitize_provider_items(fields);
    if let Some(Value::Object(origin)) = fields.get_mut(ENVELOPE)
        && let Some(Value::Object(extras)) = origin.get_mut("extras")
    {
        sanitize_provider_items(extras);
    }
}

/// Records the context window start a response was generated after: native
/// reasoning is signed over that window's prefix.
pub(crate) fn record_context_from(message: &mut Value, from: usize) {
    if let Value::Object(fields) = message
        && let Some(Value::Object(origin)) = fields.get_mut(ENVELOPE)
    {
        origin.insert("context_from".into(), Value::number(from));
    }
}

/// Drops native reasoning signed over a different context window. A
/// compaction boundary replaces the prefix those blocks were bound to, while
/// the retained text and tool calls still read correctly after the summary.
/// The archived transcript keeps every block.
pub(crate) fn without_stale_reasoning(message: &Value, from: usize) -> Value {
    let mut message = message.clone();
    // Unmarked reasoning is retained only in the original window (start 1).
    let generated = message.get(ENVELOPE).map(|origin| {
        origin
            .get("context_from")
            .and_then(Value::as_usize)
            .unwrap_or(1)
    });
    if generated.is_none_or(|generated| generated == from) {
        return message;
    }
    if let Value::Object(fields) = &mut message
        && let Some(Value::Object(origin)) = fields.get_mut(ENVELOPE)
        && let Some(Value::Object(extras)) = origin.get_mut("extras")
        && let Some(Value::Array(blocks)) = extras.get_mut("anthropic_blocks")
    {
        blocks.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking")
            )
        });
    }
    message
}

pub(crate) fn output_tokens(message: &Value) -> Option<usize> {
    message.get(ENVELOPE)?.get("output_tokens")?.as_usize()
}

pub(crate) fn output_tokens_for(message: &Value, current: &Origin) -> Option<usize> {
    (Origin::parse(message.get(ENVELOPE)?).ok().as_ref() == Some(current))
        .then(|| output_tokens(message))
        .flatten()
}

/// A different model or account receives portable text, not the measured native response.
pub(crate) fn retain_output_measurement(message: &mut Value, current: &Origin) {
    if message
        .get(ENVELOPE)
        .and_then(|value| Origin::parse(value).ok())
        .as_ref()
        != Some(current)
        && let Value::Object(fields) = message
        && let Some(Value::Object(origin)) = fields.get_mut(ENVELOPE)
    {
        origin.remove("output_tokens");
    }
}

/// Marks a newly received message and moves nonportable fields into its
/// original backend's envelope. Already marked messages retain their origin.
pub fn stamp(message: &mut Value, origin: &Origin) {
    let Value::Object(fields) = message else {
        return;
    };
    if fields.contains_key(ENVELOPE) {
        return;
    }
    let mut extras = BTreeMap::new();
    for (key, value) in std::mem::take(fields) {
        if CORE.contains(&key.as_str()) {
            fields.insert(key, value);
        } else {
            extras.insert(key, value);
        }
    }
    let mut envelope = origin.value();
    if let Value::Object(fields) = &mut envelope {
        fields.insert("extras".into(), Value::Object(extras));
    }
    fields.insert(ENVELOPE.into(), envelope);
}

/// The durable fields that any backend can read. Context summaries use this
/// view so opaque native data cannot leak into another model.
pub fn portable(message: &Value) -> Value {
    let Value::Object(fields) = message else {
        return message.clone();
    };
    let mut portable = Value::Object(
        fields
            .iter()
            .filter(|(key, _)| CORE.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    if let Value::Object(fields) = &mut portable
        && let Some(Value::Array(calls)) = fields.get("tool_calls")
    {
        let canonical = calls
            .iter()
            .map(ToolCall::parse)
            .collect::<Result<Vec<_>, _>>();
        match canonical {
            Ok(canonical) => {
                fields.insert(
                    "tool_calls".into(),
                    Value::Array(canonical.iter().map(ToolCall::value).collect()),
                );
            }
            Err(_) => {
                fields.remove("tool_calls");
            }
        }
    }
    portable
}

/// An explicit history read shows the original native fields and their origin.
/// Inline binary data from old archives is omitted from that text view; the
/// stored archive is untouched and attachment references remain readable.
pub fn history(message: &Value) -> Value {
    let mut shown = message.clone();
    let Value::Object(fields) = &mut shown else {
        return shown;
    };
    for (key, value) in fields {
        if !CORE.contains(&key.as_str()) {
            omit_inline_binary(value);
        }
    }
    shown
}

fn omit_inline_binary(value: &mut Value) {
    match value {
        Value::String(text) if text.starts_with("data:") && text.contains(";base64,") => {
            *value = Value::string("[inline binary data omitted]");
        }
        Value::Array(items) => items.iter_mut().for_each(omit_inline_binary),
        Value::Object(fields) => fields.values_mut().for_each(omit_inline_binary),
        _ => {}
    }
}

/// The request-only field naming the conversation's prompt-cache retention.
pub(crate) const RETENTION_MARKER: &str = "jecode_cache_retention";

/// Returns a backend input projection, restoring opaque fields only for the
/// exact backend and model that wrote them. The backend then materializes
/// and removes local attachment metadata.
pub fn project(message: &Value, current: &Origin) -> Value {
    let Value::Object(fields) = message else {
        return message.clone();
    };
    let Value::Object(mut projected) = portable(message) else {
        unreachable!()
    };
    // Request-only runtime state is consumed by adapters at the wire boundary.
    // It never enters the durable transcript or a provider's request fields.
    if fields.get("jecode_request_state") == Some(&Value::Bool(true)) {
        projected.insert("jecode_request_state".into(), Value::Bool(true));
    }
    for key in ["jecode_cache_prefix", RETENTION_MARKER] {
        if let Some(value) = fields.get(key) {
            projected.insert(key.into(), value.clone());
        }
    }
    match fields.get(ENVELOPE) {
        Some(Value::Object(envelope))
            if envelope.get("backend").and_then(Value::as_str)
                == Some(current.backend.as_str())
                && envelope.get("model").and_then(Value::as_str)
                    == Some(current.model.as_str())
                && envelope.get("account").and_then(Value::as_str)
                    == current.account.as_deref() =>
        {
            if let Some(Value::Object(extras)) = envelope.get("extras") {
                projected.extend(
                    extras
                        .iter()
                        .filter(|(key, _)| {
                            !CORE.contains(&key.as_str()) && key.as_str() != ENVELOPE
                        })
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
        }
        _ => {}
    }
    Value::Object(projected)
}

#[cfg(test)]
mod tests;
