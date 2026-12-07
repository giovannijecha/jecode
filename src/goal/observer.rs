//! One live control channel shared by the foreground and its worker.

use super::{Decision, Goal, Proposal, Reply, Status, objective};
use crate::{
    cancel::Cancellation,
    redact::Redactor,
    sessions::{Handle, now},
};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
pub struct Observer(Arc<(Mutex<State>, Condvar)>);

#[derive(Default)]
struct State {
    handle: Option<Handle>,
    redactor: Option<Redactor>,
    current: Option<Goal>,
    revision: u64,
    ready: bool,
    suppress_events: bool,
    available: bool,
    pending: Option<Proposal>,
    answer: Option<Reply>,
}

impl State {
    fn redact(&self, text: &str) -> String {
        self.redactor
            .as_ref()
            .map_or_else(|| text.to_owned(), |r| r.text(text))
    }

    fn save(&mut self, next: Option<Goal>, ready: bool) -> Result<(), String> {
        let handle = self.handle.as_ref().ok_or("Goals need session storage")?;
        handle.save_goal(next.clone())?;
        self.revision = next
            .as_ref()
            .map_or(self.revision.wrapping_add(1), |g| g.revision);
        self.current = next;
        self.ready = ready;
        Ok(())
    }

    fn started(&self, objective: String) -> Goal {
        let time = now();
        Goal {
            objective,
            status: Status::Active,
            detail: None,
            revision: self.revision.wrapping_add(1),
            turns: 0,
            started: time,
            updated: time,
        }
    }

    fn replace(&mut self, revision: u64, text: &str, ready: bool) -> Result<Goal, String> {
        let old = self
            .current
            .as_ref()
            .filter(|old| old.revision == revision)
            .ok_or("The goal changed; review the new objective again")?;
        let text = self.redact(objective(text)?);
        if text == old.objective {
            return Err("Same objective; nothing to replace".into());
        }
        let mut next = self.started(text);
        if old.status != Status::Active {
            next.status = Status::Paused;
            next.detail = Some("Objective replaced".into());
        }
        self.save(Some(next.clone()), ready && next.status == Status::Active)?;
        Ok(next)
    }
}

impl Observer {
    pub(crate) fn bind(&self, handle: Option<Handle>, redactor: Redactor) {
        let mut state = self.0.0.lock().unwrap();
        let current = handle.as_ref().and_then(Handle::goal);
        let revision = current
            .as_ref()
            .map_or(state.revision.wrapping_add(1), |g| g.revision);
        *state = State {
            handle,
            redactor: Some(redactor),
            suppress_events: current.is_some(),
            current,
            revision,
            available: state.available,
            ..State::default()
        };
        self.0.1.notify_all();
    }

    pub fn current(&self) -> Option<Goal> {
        self.0.0.lock().unwrap().current.clone()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.0.0.lock().unwrap().revision
    }

    pub fn create(&self, text: &str) -> Result<Goal, String> {
        self.create_for(text, None)
    }

    pub(crate) fn create_for(&self, text: &str, revision: Option<u64>) -> Result<Goal, String> {
        let mut state = self.0.0.lock().unwrap();
        if state.current.is_some() {
            return Err("A goal is already set; propose a replacement instead".into());
        }
        if revision.is_some_and(|revision| revision != state.revision) {
            return Err("Goal state changed while this response was running".into());
        }
        let mut goal = state.started(state.redact(objective(text)?));
        if revision.is_some() {
            goal.turns = 1;
        }
        state.save(Some(goal.clone()), revision.is_none())?;
        state.suppress_events = false;
        Ok(goal)
    }

    pub fn replace(&self, expected_revision: u64, text: &str) -> Result<Goal, String> {
        self.0
            .0
            .lock()
            .unwrap()
            .replace(expected_revision, text, true)
    }

    pub fn pause(&self, reason: &str) -> Result<bool, String> {
        self.finish(None, Status::Paused, Some(reason))
    }

    pub(crate) fn finish(
        &self,
        revision: Option<u64>,
        status: Status,
        detail: Option<&str>,
    ) -> Result<bool, String> {
        let mut state = self.0.0.lock().unwrap();
        let Some(mut next) = state.current.clone().filter(|g| {
            g.status == Status::Active && revision.is_none_or(|revision| g.revision == revision)
        }) else {
            return Ok(false);
        };
        let ready = status == Status::Active;
        let revision = if ready {
            next.revision
        } else {
            next.revision.wrapping_add(1)
        };
        next.set_status(status, detail.map(|reason| state.redact(reason)), revision);
        // A failed save must not cause another provider request.
        state.ready = false;
        state.suppress_events = !ready;
        state.save(Some(next), ready)?;
        Ok(true)
    }

    pub fn resume(&self) -> Result<Goal, String> {
        let mut state = self.0.0.lock().unwrap();
        let mut next = state
            .current
            .clone()
            .ok_or("No goal; /goal <text> sets one")?;
        match next.status {
            Status::Active => return Err("Goal already active".into()),
            Status::Completed => {
                return Err("Goal is complete; set a new objective to continue".into());
            }
            Status::Paused | Status::Blocked => {}
        }
        next.set_status(Status::Active, None, next.revision.wrapping_add(1));
        state.save(Some(next.clone()), true)?;
        state.suppress_events = false;
        Ok(next)
    }

    pub fn clear(&self) -> Result<bool, String> {
        let mut state = self.0.0.lock().unwrap();
        if state.current.is_none() {
            return Ok(false);
        }
        state.save(None, false)?;
        state.suppress_events = true;
        if state.pending.is_some() && state.answer.is_none() {
            state.answer = Some(Reply::Closed);
            self.0.1.notify_all();
        }
        Ok(true)
    }

    pub(crate) fn ready(&self) -> bool {
        self.0.0.lock().unwrap().ready
    }

    pub(crate) fn begin_turn(&self, continuation: bool) -> Result<Option<u64>, String> {
        let mut state = self.0.0.lock().unwrap();
        if continuation && !state.ready {
            return Ok(None);
        }
        state.ready = false;
        state.suppress_events = false;
        let Some(mut goal) = state.current.clone().filter(|g| g.status == Status::Active) else {
            return Ok(None);
        };
        goal.turns = goal.turns.saturating_add(1);
        let revision = goal.revision;
        state.save(Some(goal), false)?;
        Ok(Some(revision))
    }

    pub(crate) fn suppresses_events(&self) -> bool {
        self.0.0.lock().unwrap().suppress_events
    }

    pub fn set_available(&self, available: bool) {
        self.0.0.lock().unwrap().available = available;
        self.0.1.notify_all();
    }

    pub fn pending(&self) -> Option<Proposal> {
        let state = self.0.0.lock().unwrap();
        if state.answer.is_none() {
            state.pending.clone()
        } else {
            None
        }
    }

    /// Commit the displayed objective before the worker gets the approval.
    pub fn answer(&self, id: &str, decision: Decision) -> Result<(), String> {
        let mut state = self.0.0.lock().unwrap();
        let Some(proposal) = state
            .pending
            .clone()
            .filter(|proposal| proposal.id == id && state.answer.is_none())
        else {
            return Err("This goal proposal is no longer waiting".into());
        };
        state.answer = Some(match decision {
            Decision::Replace => Reply::Replaced(state.replace(
                proposal.current.revision,
                &proposal.objective,
                false,
            )?),
            Decision::Keep => Reply::Declined,
            Decision::Close => Reply::Closed,
        });
        self.0.1.notify_all();
        Ok(())
    }

    pub(crate) fn propose(
        &self,
        revision: u64,
        id: &str,
        text: &str,
        reason: Option<&str>,
    ) -> Result<Option<Proposal>, String> {
        let mut state = self.0.0.lock().unwrap();
        let current = state
            .current
            .clone()
            .filter(|g| g.revision == revision)
            .ok_or("No matching goal to replace")?;
        let objective = state.redact(objective(text)?);
        if objective == current.objective {
            return Err("Same objective; nothing to replace".into());
        }
        if !state.available {
            return Ok(None);
        }
        if state.pending.is_some() {
            return Err("A goal proposal is already waiting".into());
        }
        let proposal = Proposal {
            id: state.redact(id),
            current,
            objective,
            reason: reason.map(|text| state.redact(text)),
        };
        state.pending = Some(proposal.clone());
        Ok(Some(proposal))
    }

    pub(crate) fn wait(&self, token: &Cancellation) -> Reply {
        let mut state = self.0.0.lock().unwrap();
        let decision = loop {
            if let Some(decision) = state.answer.take() {
                break decision;
            }
            if !state.available || state.pending.is_none() || token.requested() {
                break Reply::Closed;
            }
            state = self
                .0
                .1
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap()
                .0;
        };
        state.pending = None;
        decision
    }
}
