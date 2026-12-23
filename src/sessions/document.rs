use super::{canonical, identifier, now, valid_id};
use crate::attachments::Prompt;
use crate::backend::{Routing, validate_model};
use crate::{effort::Effort, json::Value};
use std::path::PathBuf;

mod input;
pub use input::{Draft, Input};

#[derive(Clone, Default)]
pub struct Pending {
    pub active: bool,
    pub tool: Option<String>,
    /// IDs for a concurrent read batch, including interrupted calls.
    pub reads: Vec<String>,
    /// Calls launched together. Results may complete before earlier calls.
    pub batch: Vec<String>,
    /// Durable completed calls awaiting source-order transcript insertion.
    pub completed: Vec<Value>,
    pub partial: String,
}

#[derive(Clone)]
pub struct Document {
    pub id: String,
    pub created: u64,
    pub updated: u64,
    pub directory: PathBuf,
    pub model: Option<String>,
    pub backend: String,
    pub effort: Effort,
    pub compatible_from: usize,
    pub messages: Vec<Value>,
    pub events: Vec<Value>,
    pub pending: Pending,
    pub input: Input,
    pub context: crate::context::Context,
    pub routing: Routing,
    /// The mode the conversation started in; later changes are events.
    pub mode: Option<crate::mode::Mode>,
    /// Optional historical title. New conversations are identified locally.
    pub title: Option<String>,
    pub goal: Option<crate::goal::Goal>,
}

impl Document {
    /// A conversation without a recorded mode must never inherit Full on resume.
    pub fn current_mode(&self) -> crate::mode::Mode {
        self.events
            .iter()
            .rev()
            .find(|event| event.get("type").and_then(Value::as_str) == Some("mode"))
            .map_or_else(
                || self.mode.unwrap_or_default(),
                |event| {
                    event
                        .get("mode")
                        .and_then(Value::as_str)
                        .and_then(crate::mode::Mode::parse)
                        .unwrap_or_default()
                },
            )
    }

    pub fn new(directory: PathBuf, model: String, effort: Effort) -> Result<Self, String> {
        let directory = canonical(&directory)?;
        let timestamp = now();
        Ok(Self {
            id: identifier(),
            created: timestamp,
            updated: timestamp,
            directory,
            model: (!model.is_empty()).then_some(model),
            backend: "openrouter".into(),
            effort,
            compatible_from: 0,
            messages: vec![],
            events: vec![],
            pending: Pending::default(),
            input: Input::default(),
            context: crate::context::Context::default(),
            routing: Routing::Auto,
            mode: None,
            title: None,
            goal: None,
        })
    }

    /// A copy without messages or events, for a checkpoint that appends only
    /// the history its journal lacks.
    pub(super) fn without_history(&self) -> Self {
        Self {
            id: self.id.clone(),
            created: self.created,
            updated: self.updated,
            directory: self.directory.clone(),
            model: self.model.clone(),
            backend: self.backend.clone(),
            effort: self.effort,
            compatible_from: self.compatible_from,
            messages: Vec::new(),
            events: Vec::new(),
            pending: self.pending.clone(),
            input: self.input.clone(),
            context: self.context.clone(),
            routing: self.routing.clone(),
            mode: self.mode,
            title: self.title.clone(),
            goal: self.goal.clone(),
        }
    }

    pub fn meaningful(&self) -> bool {
        self.goal.is_some()
            || self.messages.iter().any(|message| {
                matches!(
                    message.get("role").and_then(Value::as_str),
                    Some("user" | "assistant")
                )
            })
            || self
                .events
                .iter()
                .any(|event| event.get("type").and_then(Value::as_str) == Some("collaboration"))
            || !self.input.attachment_ids().is_empty()
    }

    pub fn model_label(&self) -> &str {
        model_label(self.model.as_deref())
    }

    /// Display only, never a selector. Keep old titles separate from the first request.
    pub fn preview(&self) -> String {
        let first = self
            .messages
            .iter()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str);
        let draft;
        let text = if let Some(text) =
            first.or_else(|| self.goal.as_ref().map(|g| g.objective.as_str()))
        {
            text
        } else {
            draft = self.input.draft.prompt().display();
            &draft
        };
        // Stop even in the middle of a very long word: this runs on each save.
        let mut space = true;
        let mut preview: String = text
            .chars()
            .filter_map(|ch| {
                if ch.is_whitespace() {
                    let separator = (!space).then_some(' ');
                    space = true;
                    separator
                } else if ch.is_control() {
                    None
                } else {
                    space = false;
                    Some(ch)
                }
            })
            .take(super::summary::PREVIEW_CHARS)
            .collect();
        preview.truncate(preview.trim_end().len());
        if preview.is_empty() {
            "No text preview".into()
        } else {
            preview
        }
    }

    #[cfg(test)]
    pub fn value(&self) -> Value {
        let Value::Object(mut state) = self.state_value() else {
            unreachable!()
        };
        state.insert("messages".into(), Value::Array(self.messages.clone()));
        state.insert("events".into(), Value::Array(self.events.clone()));
        Value::Object(state)
    }

    pub(super) fn state_value(&self) -> Value {
        Value::object([
            ("format", Value::string("jecode.session")),
            ("format_version", Value::number(2)),
            ("jecode_version", Value::string(env!("CARGO_PKG_VERSION"))),
            ("id", Value::string(&self.id)),
            ("created_at_unix_ms", Value::number(self.created)),
            ("updated_at_unix_ms", Value::number(self.updated)),
            (
                "working_directory",
                Value::string(self.directory.to_string_lossy()),
            ),
            (
                "model",
                self.model.as_ref().map_or(Value::Null, Value::string),
            ),
            ("backend", Value::string(&self.backend)),
            ("effort", Value::string(self.effort.name())),
            ("compatible_from", Value::number(self.compatible_from)),
            (
                "pending",
                Value::object([
                    ("active", Value::Bool(self.pending.active)),
                    (
                        "tool",
                        self.pending
                            .tool
                            .as_ref()
                            .map_or(Value::Null, Value::string),
                    ),
                    (
                        "reads",
                        Value::Array(self.pending.reads.iter().map(Value::string).collect()),
                    ),
                    (
                        "batch",
                        Value::Array(self.pending.batch.iter().map(Value::string).collect()),
                    ),
                    ("completed", Value::Array(self.pending.completed.clone())),
                    ("partial_text", Value::string(&self.pending.partial)),
                ]),
            ),
            ("input", self.input.value()),
            ("context", self.context.value()),
            ("routing", self.routing.value()),
            (
                "mode",
                self.mode
                    .map_or(Value::Null, |mode| Value::string(mode.id())),
            ),
            (
                "title",
                self.title.as_ref().map_or(Value::Null, Value::string),
            ),
            (
                "goal",
                self.goal
                    .as_ref()
                    .map_or(Value::Null, crate::goal::Goal::value),
            ),
        ])
    }

    #[cfg(test)]
    pub fn parse(value: &Value) -> Result<Self, String> {
        let document = Self::parse_state(
            value,
            array(value, "messages")?.to_vec(),
            array(value, "events")?.to_vec(),
        )?;
        super::context::validate(&document)?;
        Ok(document)
    }

    pub(super) fn parse_state(
        value: &Value,
        messages: Vec<Value>,
        events: Vec<Value>,
    ) -> Result<Self, String> {
        if string(value, "format")? != "jecode.session" || integer(value, "format_version")? != 2 {
            return Err(super::UNSUPPORTED.into());
        }
        let id = string(value, "id")?.to_string();
        if !valid_id(&id) {
            return Err("Invalid session identifier".into());
        }
        let directory = PathBuf::from(string(value, "working_directory")?);
        if !directory.is_absolute() {
            return Err("Session directory must be absolute".into());
        }
        let model = parse_model(value)?;
        let backend = match required(value, "backend")? {
            Value::String(id) if !id.is_empty() && !id.chars().any(char::is_control) => id.clone(),
            _ => return Err("Invalid saved backend identifier".into()),
        };
        crate::backend::validate_id(&backend)?;
        let pending = required(value, "pending")?;
        let active = match required(pending, "active")? {
            Value::Bool(active) => *active,
            _ => return Err("Invalid pending turn state".into()),
        };
        let mut context = crate::context::Context::parse(Some(required(value, "context")?))?;
        context.restore_returned(&events, messages.len());
        let document = Self {
            id,
            directory,
            model,
            backend,
            created: integer(value, "created_at_unix_ms")?,
            updated: integer(value, "updated_at_unix_ms")?,
            effort: Effort::parse(string(value, "effort")?)?,
            compatible_from: usize::try_from(integer(value, "compatible_from")?)
                .map_err(|_| "Invalid model compatibility boundary")?,
            messages,
            events,
            pending: Pending {
                active,
                tool: match required(pending, "tool")? {
                    Value::Null => None,
                    Value::String(id) if !id.is_empty() => Some(id.clone()),
                    _ => return Err("Invalid pending tool".into()),
                },
                reads: pending_ids(pending, "reads")?,
                batch: pending_ids(pending, "batch")?,
                completed: match required(pending, "completed")? {
                    Value::Array(completed) => completed.clone(),
                    _ => return Err("Invalid pending completed calls".into()),
                },
                partial: string(pending, "partial_text")?.into(),
            },
            input: Input::parse(required(value, "input")?)?,
            context,
            routing: Routing::parse(required(value, "routing")?)
                .ok_or("Invalid saved routing preference")?,
            mode: match value.get("mode") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .and_then(crate::mode::Mode::parse)
                        .ok_or("Invalid saved mode: expected inspect or full")?,
                ),
            },
            goal: match value.get("goal") {
                None | Some(Value::Null) => None,
                Some(goal) => Some(crate::goal::Goal::parse(goal)?),
            },
            title: match required(value, "title")? {
                Value::Null => None,
                Value::String(title)
                    if !title.is_empty()
                        && title.chars().count() <= 100
                        && !title.chars().any(char::is_control) =>
                {
                    Some(title.clone())
                }
                _ => return Err("Invalid session title".into()),
            },
        };
        Ok(document)
    }
}

fn pending_ids(pending: &Value, key: &str) -> Result<Vec<String>, String> {
    match required(pending, key)? {
        Value::Array(ids) => ids
            .iter()
            .map(|id| {
                id.as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Invalid pending {key} call"))
            })
            .collect(),
        _ => Err(format!("Invalid pending {key}")),
    }
}

pub(super) fn model_label(model: Option<&str>) -> &str {
    model.unwrap_or("Not selected")
}

pub(super) fn parse_model(value: &Value) -> Result<Option<String>, String> {
    match required(value, "model")? {
        Value::Null => Ok(None),
        Value::String(model) => {
            validate_model(model)?;
            Ok(Some(model.clone()))
        }
        _ => Err("Invalid saved model selection".into()),
    }
}

fn prompts(values: &[Prompt]) -> Value {
    Value::Array(values.iter().map(Prompt::value).collect())
}

pub(super) fn required<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value
        .get(key)
        .ok_or_else(|| format!("Session is missing {key}"))
}
pub(super) fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    required(value, key)?
        .as_str()
        .ok_or_else(|| format!("Invalid session {key}"))
}
pub(super) fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    required(value, key)?
        .as_array()
        .ok_or_else(|| format!("Invalid session {key}"))
}
pub(super) fn integer(value: &Value, key: &str) -> Result<u64, String> {
    match required(value, key)? {
        Value::Number(number) => number.parse().map_err(|_| format!("Invalid session {key}")),
        _ => Err(format!("Invalid session {key}")),
    }
}
fn prompt_list(value: &Value, key: &str, limit: usize) -> Result<Vec<Prompt>, String> {
    let values = array(value, key)?;
    if values.len() > limit {
        return Err(format!("Too many saved {key}"));
    }
    values
        .iter()
        .map(|value| Prompt::parse(value).map_err(|_| format!("Invalid saved {key}")))
        .collect()
}
