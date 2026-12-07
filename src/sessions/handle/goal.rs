use super::{Document, Handle};
use crate::{
    goal::{Goal, Status},
    redact::Redactor,
};
use std::time::Instant;

/// Reopening a saved conversation grants no permission to start a new turn.
pub(super) fn reopen(document: &mut Document, redactor: &Redactor) -> bool {
    let Some(mut goal) = document.goal.take().map(|goal| goal.redacted(redactor)) else {
        return false;
    };
    let paused = goal.status == Status::Active;
    if paused {
        goal.set_status(
            Status::Paused,
            Some("Session reopened".into()),
            goal.revision.wrapping_add(1),
        );
    }
    document.goal = Some(goal);
    paused
}

impl Handle {
    pub(crate) fn goal(&self) -> Option<Goal> {
        self.0.live.lock().unwrap().document.goal.clone()
    }

    /// Goal changes can come from the foreground while a worker owns the
    /// agent. Serialize them with checkpoints, without copying the transcript.
    pub(crate) fn save_goal(&self, goal: Option<Goal>) -> Result<(), String> {
        let _io = self.0.io.lock().unwrap();
        let previous = {
            let mut live = self.0.live.lock().unwrap();
            if live.deleted {
                return Err("This session was deleted; start a new conversation".into());
            }
            let goal = goal.map(|goal| goal.redacted(&live.redactor));
            live.dirty = Some(Instant::now());
            live.revision = live.revision.wrapping_add(1);
            std::mem::replace(&mut live.document.goal, goal)
        };
        let result = self.save_locked_io();
        if result.is_err() {
            self.0.live.lock().unwrap().document.goal = previous;
        }
        result
    }
}
