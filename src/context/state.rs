//! Runtime state at fixed positions. Each update stays where it was first
//! sent, so a later one replaces it in meaning while every earlier request
//! remains an identical, reusable prefix for provider prompt caches.
//! Project rules, personal skills and session state advance independently.
//! Continuations mark a position without superseding any of them.

use super::{Context, Value};

const STATE_PREFIX: &str = "Jecode session state, current until a later session state update. This is runtime context, not a new user task. Continue the existing task using the current state below.";

pub(crate) const CONTINUATION: &str =
    "No new user message. Continue from the current session state.";

// Saved states keep their original text. Only the opening label identifies
// the source: file contents and descriptions can quote any other label.
pub(crate) const PROJECT_HEADER: &str = "Jecode project instructions snapshot.";
pub(crate) const SKILLS_HEADER: &str = "Jecode skill catalog snapshot.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StateKind {
    Project,
    Skills,
    Session,
    Continuation,
    Combined,
}

impl StateKind {
    fn of(text: &str) -> Self {
        if text.starts_with(PROJECT_HEADER) {
            Self::Project
        } else if text.starts_with(SKILLS_HEADER) {
            Self::Skills
        } else if text.starts_with("Jecode instruction snapshot.") {
            // An already anchored joint snapshot speaks for both sources.
            // Replay it verbatim; do not try to split user-provided text.
            Self::Combined
        } else if text == CONTINUATION {
            Self::Continuation
        } else {
            Self::Session
        }
    }
}

/// Runtime state the model saw at a fixed point: before source message `before`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestState {
    pub before: usize,
    pub text: String,
}

impl RequestState {
    pub(crate) fn kind(&self) -> StateKind {
        StateKind::of(&self.text)
    }

    fn covers(&self, kind: StateKind) -> bool {
        let saved = self.kind();
        saved == kind
            || (saved == StateKind::Combined
                && matches!(kind, StateKind::Project | StateKind::Skills))
    }
}

/// The anchored message that carries runtime state. Instruction snapshots
/// and continuations already have their own wording.
pub fn state_message(text: &str) -> Value {
    let content = if StateKind::of(text) == StateKind::Session {
        format!("{STATE_PREFIX}\n\n{text}")
    } else {
        text.to_owned()
    };
    Value::object([
        ("role", Value::string("user")),
        ("jecode_request_state", Value::Bool(true)),
        ("content", Value::string(content)),
    ])
}

pub(super) fn value(states: &[RequestState]) -> Value {
    Value::Array(
        states
            .iter()
            .map(|state| {
                Value::object([
                    ("before", Value::number(state.before)),
                    ("text", Value::string(&state.text)),
                ])
            })
            .collect(),
    )
}

pub(super) fn parse(value: Option<&Value>) -> Result<Vec<RequestState>, String> {
    let states = value.ok_or("Missing saved request states")?;
    states
        .as_array()
        .ok_or("Invalid saved request states")?
        .iter()
        .map(|state| {
            Some(RequestState {
                before: state.get("before")?.as_usize()?,
                text: state.get("text")?.as_str()?.to_owned(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "Invalid saved request state".into())
}

impl Context {
    /// State updates inside the current window, in the order they were sent.
    pub fn visible_states(&self) -> impl Iterator<Item = &RequestState> {
        self.states
            .iter()
            .filter(move |state| state.before >= self.from)
    }

    fn last_record(&self, kind: StateKind) -> Option<&RequestState> {
        self.states.iter().rfind(|state| state.covers(kind))
    }

    pub(crate) fn latest_state(&self, kind: StateKind) -> Option<&RequestState> {
        self.last_record(kind)
            .filter(|state| state.before >= self.from)
    }

    /// A source hidden by compaction must be restated, even if it is now
    /// empty. Otherwise a summary could silently reinstate withdrawn rules.
    pub(crate) fn pending_snapshot(
        &self,
        kind: StateKind,
        active: bool,
        render: impl FnOnce() -> String,
    ) -> Option<String> {
        let previous = self.last_record(kind);
        if !active && previous.is_none() {
            return None;
        }
        let text = render();
        let visible = previous.filter(|state| state.before >= self.from);
        (visible.is_none_or(|state| state.text != text)).then_some(text)
    }

    /// Keep a record outside the window only for sources no longer visible.
    /// Retaining by index preserves order, even for states at the same position.
    pub(crate) fn compact_states(&mut self) {
        let last = [StateKind::Project, StateKind::Skills]
            .map(|kind| self.states.iter().rposition(|state| state.covers(kind)));
        self.states = std::mem::take(&mut self.states)
            .into_iter()
            .enumerate()
            .filter_map(|(i, state)| {
                (state.before >= self.from || last.contains(&Some(i))).then_some(state)
            })
            .collect();
    }

    /// A source may first appear on the accepted in-place summary request.
    /// Keep that evidence with the summarized range, never in the visible
    /// conversation: the next normal request still needs its own snapshot.
    pub(crate) fn remember_summary_sources(&mut self, start: usize, updates: Vec<RequestState>) {
        debug_assert!(start < self.from);
        for mut update in updates {
            let kind = update.kind();
            if matches!(kind, StateKind::Project | StateKind::Skills)
                && self.last_record(kind).is_none()
            {
                update.before = start;
                let at = self.states.partition_point(|state| state.before <= start);
                self.states.insert(at, update);
            }
        }
    }

    /// Records state first sent before source message `before`. Unchanged
    /// state of the same kind is already visible, so it is not repeated.
    pub fn anchor_state(&mut self, before: usize, text: String) {
        let kind = StateKind::of(&text);
        let unchanged = if kind == StateKind::Continuation {
            self.states
                .iter()
                .any(|state| state.before == before && state.text == text)
        } else {
            self.latest_state(kind)
                .is_some_and(|state| state.text == text)
        };
        if !unchanged {
            self.states.retain(|state| state.before <= before);
            self.states.push(RequestState { before, text });
        }
    }
}
