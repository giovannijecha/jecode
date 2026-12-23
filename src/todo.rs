//! Conversation plans. Successful plan changes are immutable snapshots in tool history.

use crate::json::{self, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub note: String,
    pub agent: Option<String>,
}

impl Task {
    fn parse(value: &Value) -> Result<Self, String> {
        let id = required_text(value, "id")?;
        if !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("Task id must use letters, digits, '-' or '_'".into());
        }
        let task = Self {
            id: id.into(),
            title: required_text(value, "title")?.into(),
            status: required_text(value, "status")?.into(),
            note: optional_text(value, "note")?.unwrap_or_default(),
            agent: optional_text(value, "agent")?,
        };
        task.check_status()?;
        Ok(task)
    }

    fn check_status(&self) -> Result<(), String> {
        match self.status.as_str() {
            "blocked" if self.note.trim().is_empty() => {
                Err("A blocked task needs a reason in note".into())
            }
            "pending" | "in_progress" | "waiting" | "blocked" | "done" | "cancelled" => Ok(()),
            status => Err(format!("Invalid task status: {status}")),
        }
    }

    fn patch(&mut self, change: &Value) -> Result<(), String> {
        let Value::Object(fields) = change else {
            return Err("Expected a task object".into());
        };
        if fields.len() < 2 {
            return Err("Include at least one task field to change".into());
        }
        for (key, value) in fields {
            match key.as_str() {
                "id" => continue,
                "title" => self.title = required_text(change, key)?.into(),
                "status" => self.status = required_text(change, key)?.into(),
                "note" => self.note = single_line(value, key)?,
                "agent" => {
                    let agent = single_line(value, key)?;
                    self.agent = (!agent.is_empty()).then_some(agent);
                }
                _ => return Err(format!("Invalid task field or value: {key}")),
            }
        }
        self.check_status()
    }

    pub fn value(&self) -> Value {
        let mut value = Value::object([
            ("id", Value::string(&self.id)),
            ("title", Value::string(&self.title)),
            ("status", Value::string(&self.status)),
            ("note", Value::string(&self.note)),
        ]);
        if let (Some(agent), Value::Object(fields)) = (&self.agent, &mut value) {
            fields.insert("agent".into(), Value::string(agent));
        }
        value
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub title: String,
    pub revision: usize,
    pub tasks: Vec<Task>,
}

impl Plan {
    pub fn empty() -> Self {
        Self {
            title: String::new(),
            revision: 0,
            tasks: Vec::new(),
        }
    }

    pub fn parse(value: &Value) -> Result<Self, String> {
        let revision = value
            .get("revision")
            .and_then(Value::as_usize)
            .ok_or("revision must be a non-negative integer")?;
        let tasks = parse_tasks(value)?;
        let title = if revision == 0
            && tasks.is_empty()
            && value.get("title").and_then(Value::as_str) == Some("")
        {
            String::new()
        } else {
            required_text(value, "title")?.into()
        };
        Ok(Self {
            title,
            revision,
            tasks,
        })
    }

    pub fn set(arguments: &Value, previous: Option<&Self>) -> Result<Self, String> {
        let revision = previous
            .map_or(0, |plan| plan.revision)
            .checked_add(1)
            .ok_or("Plan revision limit reached")?;
        Ok(Self {
            title: required_text(arguments, "title")?.into(),
            revision,
            tasks: parse_tasks(arguments)?,
        })
    }

    pub fn value(&self) -> Value {
        Value::object([
            ("title", Value::string(&self.title)),
            ("revision", Value::number(self.revision)),
            (
                "tasks",
                Value::Array(self.tasks.iter().map(Task::value).collect()),
            ),
        ])
    }

    /// Patch an owned copy from history. A rejected patch drops the whole
    /// candidate, so a tool result can only publish one complete revision.
    pub fn update(mut self, arguments: &Value) -> Result<Self, String> {
        if arguments.get("title").is_some() {
            return Err("Use set to change the plan title".into());
        }
        let changes = arguments
            .get("tasks")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .ok_or("update requires one or more task changes")?;
        // Index only the patch, not every task in a potentially large plan.
        let mut patches = BTreeMap::new();
        for change in changes {
            let id = required_text(change, "id")?;
            if patches.insert(id, change).is_some() {
                return Err(format!("Duplicate task id: {id}"));
            }
        }
        for task in &mut self.tasks {
            if let Some(change) = patches.remove(task.id.as_str()) {
                task.patch(change)?;
            }
        }
        if let Some((id, _)) = patches.first_key_value() {
            return Err(format!("Unknown task id: {id}"));
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("Plan revision limit reached")?;
        Ok(self)
    }

    /// Every task is done or cancelled; the next set starts a new plan.
    pub fn finished(&self) -> bool {
        self.tasks
            .iter()
            .all(|task| matches!(task.status.as_str(), "done" | "cancelled"))
    }
}

/// Whether a todo_list call creates a plan after `current`: a set when there
/// is no plan yet or the previous one finished. Reads, updates and replans
/// of an open plan do not.
pub fn creates(current: Option<&Plan>, arguments: &Value) -> bool {
    arguments.get("action").and_then(Value::as_str) == Some("set")
        && current.is_none_or(Plan::finished)
}

/// A task's phase as the user reads it: the main agent's mark, joined with its
/// collaborator's lifecycle while the main agent has not marked the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    NotStarted,
    InProgress,
    Waiting,
    Blocked,
    AwaitingReview,
    Failed,
    Done,
    Cancelled,
}

impl Phase {
    /// `owner` is the task's collaborator record from the runtime, if any.
    pub fn of(task: &Task, owner: Option<&Value>) -> Self {
        let lifecycle = owner.and_then(|record| record.get("state").and_then(Value::as_str));
        match (task.status.as_str(), lifecycle) {
            ("done", _) => Self::Done,
            ("cancelled", _) => Self::Cancelled,
            ("waiting", _) => Self::Waiting,
            ("blocked", _) => Self::Blocked,
            ("pending" | "in_progress", Some("returned")) => Self::AwaitingReview,
            ("pending" | "in_progress", Some("failed")) => Self::Failed,
            ("in_progress", _) => Self::InProgress,
            _ => Self::NotStarted,
        }
    }

    /// The state word; not started has none. `narrow` shortens review.
    pub fn word(self, narrow: bool) -> &'static str {
        match self {
            Self::NotStarted => "",
            Self::InProgress => "in progress",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::AwaitingReview if narrow => "review",
            Self::AwaitingReview => "awaiting review",
            Self::Failed => "failed",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

/// The task's collaborator reference; blank means the main agent.
fn agent(task: &Task) -> Option<&str> {
    task.agent
        .as_deref()
        .map(str::trim)
        .filter(|agent| !agent.is_empty())
}

/// The collaborator record a task names, by ID (`a2`) or number.
pub fn owner<'a>(task: &Task, records: &'a [Value]) -> Option<&'a Value> {
    let agent = agent(task)?;
    let number = agent_number(agent);
    records
        .iter()
        .find(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(agent))
        })
        .or_else(|| {
            // A closed collaborator's number is reused; the latest holds it.
            records.iter().rev().find(|record| {
                number.is_some() && record.get("number").and_then(Value::as_usize) == number
            })
        })
}

/// `AGENT N` for a task's collaborator, or its own reference in capitals.
pub fn owner_label(task: &Task, owner: Option<&Value>) -> Option<String> {
    let agent = agent(task)?;
    let number = owner
        .and_then(|record| record.get("number").and_then(Value::as_usize))
        .or_else(|| agent_number(agent));
    Some(number.map_or_else(
        || agent.chars().take(16).collect::<String>().to_uppercase(),
        |number| format!("AGENT {number}"),
    ))
}

/// `AGENT 3`, `agent-3` and `3` name shown collaborator number 3.
/// `a3` is a stable ID and must not follow a reused number.
fn agent_number(agent: &str) -> Option<usize> {
    let lower = agent.to_ascii_lowercase();
    let digits = lower
        .strip_prefix("agent")
        .map(|rest| rest.trim_start_matches([' ', '-', '_']))
        .unwrap_or(&lower);
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

fn required_text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} must be a string"))?;
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(format!("{key} must be nonempty, single-line text"));
    }
    Ok(text)
}

fn optional_text(value: &Value, key: &str) -> Result<Option<String>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => single_line(value, key).map(Some),
    }
}

fn single_line(value: &Value, key: &str) -> Result<String, String> {
    match value {
        Value::String(text) if !text.chars().any(char::is_control) => Ok(text.clone()),
        _ => Err(format!("{key} must be single-line text")),
    }
}

fn parse_tasks(value: &Value) -> Result<Vec<Task>, String> {
    let items = value
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or("tasks must be an array")?;
    let mut ids = BTreeSet::new();
    let mut tasks = Vec::with_capacity(items.len());
    for item in items {
        let task = Task::parse(item)?;
        if !ids.insert(task.id.clone()) {
            return Err(format!("Duplicate task id: {}", task.id));
        }
        tasks.push(task);
    }
    Ok(tasks)
}

/// The plan a successful `todo_list` result carries.
pub fn plan_in(result: &Value) -> Option<Plan> {
    if result.get("error").is_some() {
        return None;
    }
    Plan::parse(result).ok().filter(|plan| plan.revision > 0)
}

/// The latest plan among the steps of one `steps` result.
fn plan_in_steps(result: &Value) -> Option<Plan> {
    result
        .get("steps")?
        .as_array()?
        .iter()
        .rev()
        .filter(|entry| entry.get("tool").and_then(Value::as_str) == Some("todo_list"))
        .find_map(|entry| plan_in(entry.get("result")?))
}

/// Find the newest successful plan change, including results removed from model context.
pub fn latest(messages: &[Value]) -> Option<Plan> {
    latest_receipt(messages).map(|receipt| receipt.plan)
}

pub(crate) struct PlanReceipt {
    pub plan: Plan,
    pub call_index: usize,
    pub result_index: usize,
}

pub(crate) fn latest_receipt(messages: &[Value]) -> Option<PlanReceipt> {
    let mut results = BTreeMap::new();
    for (index, message) in messages.iter().enumerate().rev() {
        match message.get("role").and_then(Value::as_str) {
            Some("tool") => {
                if let Some(id) = message.get("tool_call_id").and_then(Value::as_str) {
                    results.insert(id, (index, message));
                }
            }
            Some("assistant") => {
                if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for call in calls.iter().rev() {
                        let Ok(call) = crate::conversation::ToolCall::parse(call) else {
                            continue;
                        };
                        let parse: fn(&Value) -> Option<Plan> = match call.name.as_str() {
                            "steps" => plan_in_steps,
                            "todo_list"
                                if json::parse(&call.arguments).ok().is_some_and(|args| {
                                    matches!(
                                        args.get("action").and_then(Value::as_str),
                                        Some("set" | "update")
                                    )
                                }) =>
                            {
                                plan_in
                            }
                            _ => continue,
                        };
                        let Some(&(result_index, result)) = results.get(call.id.as_str()) else {
                            continue;
                        };
                        if let Some(plan) = result
                            .get("content")
                            .and_then(Value::as_str)
                            .and_then(|text| json::parse(text).ok())
                            .and_then(|result| parse(&result))
                        {
                            return Some(PlanReceipt {
                                plan,
                                call_index: index,
                                result_index,
                            });
                        }
                    }
                }
                results.clear();
            }
            _ => results.clear(),
        }
    }
    None
}

#[cfg(test)]
mod tests;
