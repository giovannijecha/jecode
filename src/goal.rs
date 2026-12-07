//! The conversation-owned objective and the commands that change it.

use crate::{json::Value, redact::Redactor};

mod observer;
pub use observer::Observer;

pub const OBJECTIVE_LIMIT: usize = 4000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Active,
    Paused,
    Blocked,
    Completed,
}

impl Status {
    pub fn id(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::Completed => "completed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Blocked => "Blocked",
            Self::Completed => "Complete",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Goal {
    pub objective: String,
    pub status: Status,
    pub detail: Option<String>,
    /// A compare-and-replace token; turn counts and progress do not change it.
    pub revision: u64,
    pub turns: usize,
    pub started: u64,
    pub updated: u64,
}

impl Goal {
    pub fn value(&self) -> Value {
        Value::object([
            ("objective", Value::string(&self.objective)),
            ("status", Value::string(self.status.id())),
            (
                "detail",
                self.detail.as_ref().map_or(Value::Null, Value::string),
            ),
            ("revision", Value::number(self.revision)),
            ("turns", Value::number(self.turns)),
            ("started_at_unix_ms", Value::number(self.started)),
            ("updated_at_unix_ms", Value::number(self.updated)),
        ])
    }

    /// What the model needs between turns. Session state is resent whenever
    /// its text changes, so the turn count, timestamps, revision and the
    /// model's own latest next step stay out; a stop reason or outcome stays in.
    pub fn state(&self) -> Value {
        let mut fields = vec![
            ("objective", Value::string(&self.objective)),
            ("status", Value::string(self.status.id())),
        ];
        if self.status != Status::Active
            && let Some(detail) = &self.detail
        {
            fields.push(("detail", Value::string(detail)));
        }
        Value::entries(fields)
    }

    pub(crate) fn parse(value: &Value) -> Result<Self, String> {
        let error = || "Invalid saved goal".to_owned();
        let count = |key| match value.get(key) {
            Some(Value::Number(number)) => number.parse::<u64>().map_err(|_| error()),
            _ => Err(error()),
        };
        let objective = value
            .get("objective")
            .and_then(Value::as_str)
            .ok_or_else(error)?;
        let status = match value.get("status").and_then(Value::as_str) {
            Some("active") => Status::Active,
            Some("paused") => Status::Paused,
            Some("blocked") => Status::Blocked,
            Some("completed") => Status::Completed,
            _ => return Err(error()),
        };
        let detail = match value.get("detail") {
            Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            _ => return Err(error()),
        };
        if objective.trim().is_empty() {
            return Err(error());
        }
        Ok(Self {
            objective: objective.to_owned(),
            status,
            detail,
            revision: count("revision")?,
            turns: usize::try_from(count("turns")?).map_err(|_| error())?,
            started: count("started_at_unix_ms")?,
            updated: count("updated_at_unix_ms")?,
        })
    }

    pub(crate) fn redacted(mut self, redactor: &Redactor) -> Self {
        self.objective = redactor.text(&self.objective);
        self.detail = self.detail.map(|detail| redactor.text(&detail));
        self
    }

    pub(crate) fn set_status(&mut self, status: Status, detail: Option<String>, revision: u64) {
        self.status = status;
        self.detail = detail;
        self.revision = revision;
        self.updated = crate::sessions::now();
    }
}

pub fn objective(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > OBJECTIVE_LIMIT {
        return Err(format!(
            "The objective needs 1–{OBJECTIVE_LIMIT} characters"
        ));
    }
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err("The objective contains a control character".into());
    }
    Ok(text)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command<'a> {
    Show,
    Set(&'a str),
    Pause,
    Resume,
    Clear,
}

pub fn command(arguments: &str) -> Command<'_> {
    let text = arguments.trim();
    if text.is_empty() {
        Command::Show
    } else if text.eq_ignore_ascii_case("pause") {
        Command::Pause
    } else if text.eq_ignore_ascii_case("resume") {
        Command::Resume
    } else if text.eq_ignore_ascii_case("clear") {
        Command::Clear
    } else {
        Command::Set(text.strip_prefix("-- ").unwrap_or(text))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Proposal {
    pub id: String,
    pub current: Goal,
    pub objective: String,
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Replace,
    Keep,
    Close,
}

pub(crate) enum Reply {
    Replaced(Goal),
    Declined,
    Closed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_words_are_actions_unless_escaped_as_an_objective() {
        assert_eq!(command("  "), Command::Show);
        assert_eq!(command(" PAUSE "), Command::Pause);
        assert_eq!(command("resume"), Command::Resume);
        assert_eq!(command("clear"), Command::Clear);
        assert_eq!(command("-- pause"), Command::Set("pause"));
        assert_eq!(
            command("Pause the rollout"),
            Command::Set("Pause the rollout")
        );
    }

    #[test]
    fn model_state_omits_counters_and_the_active_next_step() {
        let mut goal = Goal {
            objective: "Ship it".into(),
            status: Status::Active,
            detail: Some("Run the tests".into()),
            revision: 7,
            turns: 3,
            started: 1,
            updated: 2,
        };
        assert_eq!(
            goal.state().encode(),
            r#"{"objective":"Ship it","status":"active"}"#
        );
        goal.status = Status::Blocked;
        goal.detail = Some("Needs a token".into());
        assert_eq!(
            goal.state().encode(),
            r#"{"detail":"Needs a token","objective":"Ship it","status":"blocked"}"#
        );
    }
}
