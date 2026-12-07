use super::Agent;
use crate::{
    backend::ToolCall,
    events::{Event, EventSink},
    goal::{Decision, Goal, Observer, Reply, Status},
    json::{self, Value},
};

#[derive(Default)]
pub(super) struct Turn {
    pub(super) revision: Option<u64>,
    pub(super) request: u64,
    pub(super) reported: bool,
}

impl Agent {
    pub fn goals(&self) -> Observer {
        self.goals.clone()
    }

    pub(super) fn bind_goals(&mut self) {
        self.goals
            .bind(self.persistence.clone(), self.redactor.clone());
        self.goal_turn = Turn::default();
    }

    pub fn can_continue_goal(&self) -> bool {
        !self.child && self.prepared.is_none() && !self.has_pending_question() && self.goals.ready()
    }

    /// The caller owns the one foreground worker. Only explicit start/resume
    /// and a report from an active turn make another goal turn eligible.
    pub fn continue_goal(&mut self, events: &mut impl EventSink) -> Result<bool, String> {
        if !self.can_continue_goal() {
            return Ok(false);
        }
        let Some(revision) = self.goals.begin_turn(true)? else {
            return Ok(false);
        };
        let result = if self.cancellation.requested() {
            Err("Operation cancelled".into())
        } else if self.needs_configuration() {
            self.client
                .prepare()
                .and_then(|()| self.continue_with_goal(Some(revision), events))
        } else {
            self.continue_with_goal(Some(revision), events)
        };
        if result.is_err() {
            let reason = if self.cancellation.requested() {
                "Turn interrupted"
            } else {
                "Turn failed"
            };
            self.goals
                .finish(Some(revision), Status::Paused, Some(reason))?;
        }
        result
    }

    pub(super) fn drive_turn(&mut self, events: &mut impl EventSink) -> Result<(), String> {
        let revision = self.goals.begin_turn(false)?;
        self.drive_with_goal(revision, events)
    }

    pub(super) fn drive_with_goal(
        &mut self,
        revision: Option<u64>,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        self.goal_turn = Turn {
            revision,
            ..Turn::default()
        };
        let result = self.drive_requests(events);
        let cancelled = self.cancellation.requested();
        let revision = self.goal_turn.revision;
        let paused = if let Some(revision) = revision
            && (cancelled || result.is_err() || !self.goal_turn.reported)
        {
            // Stop only the revision owned by this turn. The user may
            // have explicitly resumed or changed the goal meanwhile.
            let reason = if cancelled {
                "Turn interrupted"
            } else if result.is_err() {
                "Turn failed"
            } else {
                "No next step requested"
            };
            self.goals
                .finish(Some(revision), Status::Paused, Some(reason))
        } else {
            Ok(false)
        };
        self.goal_turn = Turn::default();
        let result = result.and(paused.map(|_| ()));
        if cancelled && revision.is_some() && result.is_ok() {
            return Err("Operation cancelled".into());
        }
        result
    }

    pub(super) fn goal_tool(&mut self, call: &ToolCall, events: &mut impl EventSink) -> Value {
        let result = self.apply_goal(call, events);
        result.unwrap_or_else(|error| Value::object([("error", Value::string(error))]))
    }

    fn apply_goal(
        &mut self,
        call: &ToolCall,
        events: &mut impl EventSink,
    ) -> Result<Value, String> {
        if self.child || self.chain.is_some() {
            return Err("Only the main agent can use goal, as a standalone tool".into());
        }
        let args = json::parse(&call.arguments)?;
        crate::tools::parallel(&args)?;
        let revision = self.goal_turn.request;
        let objective = || {
            args.get("objective")
                .and_then(Value::as_str)
                .ok_or("An objective is required")
        };
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty());
        let mut applied = None;
        let outcome = match args.get("action").and_then(Value::as_str) {
            Some("create") => {
                let goal = self.goals.create_for(objective()?, Some(revision))?;
                self.goal_turn.revision = Some(goal.revision);
                "started"
            }
            Some("propose") => {
                let Some(proposal) =
                    self.goals
                        .propose(revision, &call.id, objective()?, reason)?
                else {
                    return Ok(Value::object([
                        ("outcome", Value::string("unavailable")),
                        (
                            "reason",
                            Value::string(
                                "No interactive confirmation is available; the objective has not changed",
                            ),
                        ),
                    ]));
                };
                if let Err(error) = events.emit(Event::GoalProposal { proposal }) {
                    let _ = self.goals.answer(&self.redact(&call.id), Decision::Close);
                    let _ = self.goals.wait(&self.cancellation);
                    return Err(error);
                }
                match self.goals.wait(&self.cancellation) {
                    Reply::Replaced(goal) => {
                        if self.goal_turn.revision == Some(revision) {
                            self.goal_turn.revision = Some(goal.revision);
                        }
                        applied = Some(goal);
                        "replaced"
                    }
                    Reply::Declined => "declined",
                    Reply::Closed => "closed",
                }
            }
            Some(action @ ("continue" | "completed" | "blocked" | "pause")) => {
                let (status, outcome) = match action {
                    "continue" => (Status::Active, "continue"),
                    "completed" => (Status::Completed, "completed"),
                    "blocked" => (Status::Blocked, "blocked"),
                    _ => (Status::Paused, "paused"),
                };
                if self.goal_turn.revision != Some(revision)
                    || !self.goals.finish(
                        Some(revision),
                        status,
                        reason.or((action == "pause").then_some("Paused by the model")),
                    )?
                {
                    return Err("There is no matching active goal for this turn".into());
                }
                self.goal_turn.reported = true;
                outcome
            }
            _ => {
                return Err(
                    "Unsupported goal action; only the user can resume or clear a goal".into(),
                );
            }
        };
        Ok(Value::object([
            ("outcome", Value::string(outcome)),
            (
                "goal",
                applied
                    .or_else(|| self.goals.current())
                    .as_ref()
                    .map_or(Value::Null, Goal::value),
            ),
        ]))
    }
}

pub(crate) fn goal_summary(result: &Value) -> String {
    let (label, field) = match result.get("outcome").and_then(Value::as_str) {
        Some("started") => ("Started", "objective"),
        Some("continue") => ("Continue", "detail"),
        Some("completed") => ("Complete", "detail"),
        Some("blocked") => ("Blocked", "detail"),
        Some("paused") => ("Paused", "detail"),
        Some("replaced") => ("Replaced", "objective"),
        Some("declined") => ("Kept current · declined", ""),
        Some("closed") => ("Kept current · closed", ""),
        Some("unavailable") => ("Confirmation unavailable", ""),
        _ => ("Goal", ""),
    };
    match result
        .get("goal")
        .and_then(|goal| goal.get(field))
        .and_then(Value::as_str)
    {
        Some(note) => format!("{label} · {note}"),
        None => label.into(),
    }
}

#[cfg(test)]
mod tests;
