//! Session-scoped collaborator receipts and live workers.

mod changes;
pub(crate) mod evidence;
mod log;
#[cfg(test)]
mod numbering_tests;
mod placement;
mod restore;
mod runtime;
mod slots;
#[cfg(test)]
mod slots_tests;
#[cfg(test)]
mod snapshot_tests;
mod temporary;
#[cfg(test)]
mod tests;
mod tracked;

const MAX_UPDATES: usize = 64;
const UPDATE_CHARS: usize = 2000;

use crate::{cancel::Cancellation, export::Archive, inbox::Inbox, json::Value, sessions::Handle};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
};
use tracked::Tracked;

/// Shared collaboration state and whether this handle writes agent-call receipts.
#[derive(Clone, Default)]
pub struct Observer(Arc<Shared>, bool);

/// A record as an observer last read it: its id and revision.
pub type Seen = (String, u64);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    receipt_wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    parent: Mutex<Option<(Archive, Option<Handle>)>>,
}

#[derive(Default)]
struct State {
    records: Vec<Tracked<Record>>,
    receipts: Vec<Value>,
    workers: Vec<Worker>,
    last_number: usize,
    /// Turns and calls of the main agent running now; receipts record
    /// whether one was.
    turns: usize,
    calls: usize,
    /// Turns running now, and collaborators waiting in creation/follow-up order.
    running: usize,
    queue: std::collections::VecDeque<String>,
}

impl State {
    /// The record to change; taking it advances its revision.
    fn record(&mut self, id: &str) -> Option<&mut Record> {
        self.records
            .iter_mut()
            .find(|record| record.id == id)
            .map(|record| &mut **record)
    }

    /// Only the close receipt owns the final snapshot. Earlier receipts may
    /// include the same assignment at a different version.
    fn closed_record(&self, id: &str) -> Option<&Value> {
        let event = self.receipts.iter().rev().find(|event| {
            event.get("kind").and_then(Value::as_str) == Some("closed")
                && event.get("id").and_then(Value::as_str) == Some(id)
        })?;
        event.get("records")?.as_array()?.iter().find(|record| {
            record.get("id").and_then(Value::as_str) == Some(id)
                && record.get("closed") == Some(&Value::Bool(true))
        })
    }

    /// The lowest number no open collaborator shows.
    fn free_number(&self) -> usize {
        (1..)
            .find(|number| {
                !self
                    .records
                    .iter()
                    .any(|record| !record.closed && record.number == *number)
            })
            .unwrap()
    }
}

/// The sequence in a collaborator's ID (`a7`), which numbered it before
/// shown numbers were reused.
fn sequence(record: &Value) -> usize {
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| id.strip_prefix('a'))
        .and_then(|id| id.parse().ok());
    let number = record.get("number").and_then(Value::as_usize);
    id.max(number).unwrap_or(0)
}

/// Only the turn executor is locked during a turn. Its handles remain available
/// to the scheduler for steering, cancellation and process supervision.
pub(crate) trait Child: Send {
    fn session_id(&self) -> Option<String>;
    fn session_events(&self) -> crate::export::Messages;
    fn processes(&self) -> crate::tools::processes::Observer;
    fn inbox(&self) -> Inbox;
    fn cancellation(&self) -> Cancellation;
    fn run(
        &mut self,
        prompt: String,
        emit: &mut dyn FnMut(crate::events::Event) -> Result<(), String>,
    ) -> Result<(), String>;
    fn redact(&self, path: &str) -> String;
}

type Executor = Arc<Mutex<dyn Child>>;

struct Worker {
    id: String,
    child: Executor,
    processes: crate::tools::processes::Observer,
    inbox: Inbox,
    cancellation: Cancellation,
    ready: bool,
    busy: bool,
}

#[derive(Clone)]
struct Assignment {
    version: usize,
    instructions: String,
    context: String,
}

pub(crate) struct Spec {
    pub title: String,
    pub instructions: String,
    pub context: String,
}

struct Record {
    id: String,
    number: usize,
    title: String,
    child_session: Option<String>,
    /// The running child's session events, which hold its file changes.
    session_events: Option<crate::export::Messages>,
    state: &'static str,
    directory: String,
    closed: bool,
    sent_version: usize,
    received_version: usize,
    instructions: String,
    context: String,
    pending: VecDeque<Assignment>,
    activity: String,
    updates: Vec<String>,
    updates_truncated: bool,
    tools: Vec<Value>,
    /// Assignments, messages, calls and returns in the order they happened.
    log: Vec<log::Entry>,
    /// Message ordinals handed out; the latest `updates` keep their text.
    messages: usize,
    reported_files: Vec<String>,
    files: Vec<String>,
    checks: Vec<String>,
    report: Option<(usize, String)>,
    reviewed: bool,
    error: Option<String>,
}

impl Record {
    fn value(&self) -> Value {
        Value::object([
            ("id", Value::string(&self.id)),
            ("number", Value::number(self.number)),
            ("title", Value::string(&self.title)),
            (
                "child_session",
                self.child_session
                    .as_ref()
                    .map_or(Value::Null, Value::string),
            ),
            ("state", Value::string(self.state)),
            (
                "reported_files",
                Value::Array(self.reported_files.iter().map(Value::string).collect()),
            ),
            ("directory", Value::string(&self.directory)),
            ("closed", Value::Bool(self.closed)),
            ("sent_version", Value::number(self.sent_version)),
            ("received_version", Value::number(self.received_version)),
            ("instructions", Value::string(&self.instructions)),
            ("context", Value::string(&self.context)),
            (
                "pending_instruction",
                self.pending
                    .back()
                    .map_or(Value::Null, |a| Value::string(&a.instructions)),
            ),
            (
                "pending_context",
                self.pending
                    .back()
                    .map_or(Value::Null, |a| Value::string(&a.context)),
            ),
            ("activity", Value::string(&self.activity)),
            (
                "updates",
                Value::Array(self.updates.iter().map(Value::string).collect()),
            ),
            ("updates_truncated", Value::Bool(self.updates_truncated)),
            ("tools", Value::Array(self.tools.clone())),
            (
                "log",
                log::value(&self.log, self.messages, self.updates.len()),
            ),
            (
                "files",
                Value::Array(self.files.iter().map(Value::string).collect()),
            ),
            (
                "checks",
                Value::Array(self.checks.iter().map(Value::string).collect()),
            ),
            (
                "report",
                self.report.as_ref().map_or(Value::Null, |(version, text)| {
                    Value::object([
                        ("version", Value::number(*version)),
                        ("text", Value::string(text)),
                    ])
                }),
            ),
            ("reviewed", Value::Bool(self.reviewed)),
            (
                "error",
                self.error.as_ref().map_or(Value::Null, Value::string),
            ),
        ])
    }

    fn from_value(value: &Value) -> Result<Self, String> {
        let text = |name| {
            value
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let list = |key| {
            value
                .get(key)
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let number = value
            .get("number")
            .and_then(Value::as_usize)
            .ok_or("Invalid collaborator number")?;
        let state = match text("state").as_str() {
            "running" | "stopping" => "unknown",
            "returned" => "returned",
            "failed" => "failed",
            "stopped" => "stopped",
            _ => "unknown",
        };
        let report = value.get("report").and_then(|report| {
            Some((
                report.get("version")?.as_usize()?,
                report.get("text")?.as_str()?.to_owned(),
            ))
        });
        let tools = value
            .get("tools")
            .and_then(Value::as_array)
            .unwrap_or(&[])
            .to_vec();
        let persisted = value
            .get("updates")
            .and_then(Value::as_array)
            .map_or(0, |updates| {
                updates.iter().filter_map(Value::as_str).count()
            });
        let (log, messages) = log::restore(value, persisted, tools.len())?;
        Ok(Self {
            id: text("id"),
            number,
            title: text("title"),
            child_session: value
                .get("child_session")
                .and_then(Value::as_str)
                .map(str::to_owned),
            session_events: None,
            state,
            directory: text("directory"),
            closed: value.get("closed") == Some(&Value::Bool(true)),
            sent_version: value
                .get("sent_version")
                .and_then(Value::as_usize)
                .unwrap_or(0),
            received_version: value
                .get("received_version")
                .and_then(Value::as_usize)
                .unwrap_or(0),
            instructions: text("instructions"),
            context: text("context"),
            pending: value
                .get("pending_instruction")
                .and_then(Value::as_str)
                .map(|instructions| {
                    VecDeque::from([Assignment {
                        version: value
                            .get("sent_version")
                            .and_then(Value::as_usize)
                            .unwrap_or(0),
                        instructions: instructions.to_owned(),
                        context: text("pending_context"),
                    }])
                })
                .unwrap_or_default(),
            activity: text("activity"),
            updates: value
                .get("updates")
                .and_then(Value::as_array)
                .unwrap_or(&[])
                .iter()
                .rev()
                .take(MAX_UPDATES)
                .rev()
                .filter_map(Value::as_str)
                .map(|text| text.chars().take(UPDATE_CHARS).collect())
                .collect(),
            updates_truncated: value.get("updates_truncated") == Some(&Value::Bool(true))
                || value
                    .get("updates")
                    .and_then(Value::as_array)
                    .is_some_and(|updates| updates.len() > MAX_UPDATES),
            tools,
            log,
            messages,
            reported_files: list("reported_files"),
            files: list("files"),
            checks: list("checks"),
            report,
            reviewed: value.get("reviewed") == Some(&Value::Bool(true)),
            error: value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

impl Observer {
    /// The displayed number of an open collaborator, looked up by stable ID.
    pub(crate) fn display_number(&self, id: &str) -> Option<usize> {
        self.0
            .state
            .lock()
            .unwrap()
            .records
            .iter()
            .find(|record| record.id == id)
            .map(|record| record.number)
    }

    pub(crate) fn abort_created(&self, ids: &[String]) {
        let workers = {
            let mut state = self.0.state.lock().unwrap();
            state.queue.retain(|id| !ids.contains(id));
            let mut workers = Vec::new();
            let mut index = 0;
            while index < state.workers.len() {
                if ids.contains(&state.workers[index].id) {
                    let worker = state.workers.remove(index);
                    worker.cancellation.cancel();
                    workers.push(worker);
                } else {
                    index += 1;
                }
            }
            state.records.retain(|record| !ids.contains(&record.id));
            workers
        };
        drop(workers);
        self.dispatch();
    }

    pub fn snapshot(&self) -> Vec<Value> {
        self.snapshot_since(&[])
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, value)| value)
            .collect()
    }

    /// The records in order, when any changed since `seen`: each with its
    /// revision, and its value only where `seen` lacks that revision.
    /// Records carry every tool result, so unchanged ones are not copied.
    pub fn snapshot_since(&self, seen: &[Seen]) -> Option<Vec<(Seen, Option<Value>)>> {
        let records = {
            let state = self.0.state.lock().unwrap();
            if state.records.len() == seen.len()
                && state
                    .records
                    .iter()
                    .zip(seen)
                    .all(|(record, (id, revision))| {
                        record.id == *id && record.revision() == *revision
                    })
            {
                return None;
            }
            state
                .records
                .iter()
                .map(|record| {
                    let key = (record.id.clone(), record.revision());
                    let value = (!seen.contains(&key)).then(|| record.value());
                    (key, value)
                })
                .collect::<Vec<_>>()
        };
        let Some(redactor) = self.redactor() else {
            return Some(records);
        };
        Some(
            records
                .into_iter()
                .map(|(key, value)| (key, value.map(|value| redactor.value(&value))))
                .collect(),
        )
    }

    fn redactor(&self) -> Option<crate::redact::Redactor> {
        self.0
            .parent
            .lock()
            .unwrap()
            .as_ref()
            .map(|(archive, _)| archive.redactor.clone())
    }

    /// Registers a nonblocking wake signal for newly committed receipts.
    /// It must not read the observer while publication holds its state lock.
    pub(crate) fn on_receipt(&self, notify: impl Fn() + Send + Sync + 'static) {
        *self.0.receipt_wake.lock().unwrap() = Some(Arc::new(notify));
    }

    fn wake_receipt_observer(&self) {
        let notify = self.0.receipt_wake.lock().unwrap().clone();
        if let Some(notify) = notify {
            notify();
        }
    }

    pub fn events_since(&self, cursor: usize) -> (usize, Vec<Value>) {
        let state = self.0.state.lock().unwrap();
        (
            state.receipts.len(),
            state.receipts.iter().skip(cursor).cloned().collect(),
        )
    }

    pub fn latest_return_sequence(&self) -> usize {
        self.0
            .state
            .lock()
            .unwrap()
            .receipts
            .iter()
            .rev()
            .find(|event| event.get("kind").and_then(Value::as_str) == Some("returned"))
            .and_then(|event| event.get("sequence"))
            .and_then(Value::as_usize)
            .unwrap_or(0)
    }

    pub fn stop_all(&self) {
        let workers = {
            let mut state = self.0.state.lock().unwrap();
            let ids = state
                .workers
                .iter()
                .map(|worker| worker.id.clone())
                .collect::<Vec<_>>();
            for record in &mut state.records {
                if ids.contains(&record.id) && record.state == "running" {
                    record.state = "stopping";
                }
            }
            state.queue.clear();
            for worker in &state.workers {
                worker.cancellation.cancel();
            }
            while state.running > 0 {
                state = self.0.changed.wait(state).unwrap();
            }
            std::mem::take(&mut state.workers)
        };
        drop(workers);
        let stopped = {
            let mut state = self.0.state.lock().unwrap();
            state
                .records
                .iter_mut()
                .filter(|record| record.state == "stopping")
                .map(|record| {
                    record.state = "stopped";
                    record.log.push(log::Entry::Stopped);
                    (
                        record.id.clone(),
                        record.received_version,
                        record.title.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        for (id, version, title) in stopped {
            let _ = self.receipt("stopped", Some(&id), version, &title, Vec::new());
        }
    }
}
