//! The UI observes the conversation's Goal even while its agent runs a turn.
//! Only the composer and the confirmation write to it; inspection is read-only.

use super::{
    App, Feedback, Kind, State, Worker, activity::Activity, arrival::Guard, line::Line,
    terminal::Input,
};
use crate::goal::{Command, Decision, Goal, Status, command};
use std::time::Instant;

mod input;
#[cfg(test)]
mod tests;
mod words;

pub(in crate::tui) struct Confirmation {
    origin: Origin,
    pub status: Status,
    pub current: Line,
    pub proposed: Line,
    pub reason: Option<String>,
    pub focus: Option<usize>,
    pub scroll: Option<usize>,
    guard: Option<Guard>,
    accepting_input: bool,
}

enum Origin {
    User { command: String, revision: u64 },
    Model(String),
}

impl Confirmation {
    fn new(origin: Origin, current: &Goal, proposed: &str, reason: Option<String>) -> Self {
        let (before, after) = words::comparison(&current.objective, proposed);
        Self {
            origin,
            status: current.status,
            current: before,
            proposed: after,
            reason,
            focus: None,
            scroll: None,
            guard: None,
            accepting_input: false,
        }
    }

    pub fn is_model(&self) -> bool {
        matches!(self.origin, Origin::Model(_))
    }
}

/// Commit the input owner only after its frame was written and the terminal
/// queue has drained. A bounded input pass can leave older keys in the queue.
pub(super) fn confirmation_drawn(
    state: &mut State,
    read_ahead: impl FnOnce() -> Option<Input>,
) -> Option<Input> {
    let shown = state.goal_confirmation.as_mut()?;
    if state.width < 2
        || state.height < 2
        || state.quitting.is_some()
        || state.permission.is_some()
        || state.processes.is_some()
        || state.agents_panel.is_some()
        || state.ask_panel.is_some()
    {
        shown.accepting_input = false;
        return None;
    }
    if shown.accepting_input {
        return None;
    }
    let pending = read_ahead();
    shown.accepting_input = pending.is_none();
    pending
}

impl App {
    /// A snapshot for the view, with any stored credentials masked. The pending
    /// ID comes from the live observer, not an event that can arrive after a stop.
    pub(super) fn refresh_goal(&mut self) -> bool {
        let current = self
            .goal_observer
            .current()
            .map(|goal| goal.redacted(&self.archive.redactor));
        let mut dirty = current != self.state.goal;
        self.state.goal = current;
        let shown_id = self.state.goal_confirmation.as_ref().and_then(|shown| {
            if let Origin::Model(id) = &shown.origin {
                Some(id.as_str())
            } else {
                None
            }
        });
        let pending = self.goal_observer.pending();
        if shown_id != pending.as_ref().map(|proposal| proposal.id.as_str()) {
            dirty = true;
            if let Some(proposal) = pending {
                self.make_room_for_ask();
                let mut shown = Confirmation::new(
                    Origin::Model(proposal.id),
                    &proposal.current.redacted(&self.archive.redactor),
                    &self.archive.redactor.text(&proposal.objective),
                    proposal
                        .reason
                        .map(|reason| self.archive.redactor.text(&reason)),
                );
                shown.guard = Guard::arrive(self.typed, Instant::now());
                self.state.goal_confirmation = Some(shown);
            } else {
                self.state.goal_confirmation = None;
            }
        }
        if dirty {
            self.state.changed();
        }
        dirty
    }

    pub(super) fn goal_command(&mut self, submitted: &str, arguments: &str) {
        match command(arguments) {
            Command::Show => {
                let from_commands = self.from_commands;
                self.make_room_for_ask();
                self.from_commands = from_commands;
                self.state.goal_sheet = Some(0);
            }
            Command::Set(objective) => match crate::goal::objective(objective) {
                Ok(objective) => self.propose_goal(submitted, objective),
                Err(error) => self.goal_notice(Kind::Warning, error),
            },
            Command::Pause => self.pause_goal(),
            Command::Resume => match self.goal_observer.current().map(|goal| goal.status) {
                None => self.no_goal(),
                Some(Status::Active) => self.goal_notice(Kind::Warning, "Goal already active"),
                Some(Status::Completed) => {
                    self.goal_notice(Kind::Warning, "Goal is complete · /goal <text> replaces it")
                }
                _ => match self.goal_observer.resume() {
                    Ok(_) => self.goal_notice(Kind::Notice, "Goal resumed"),
                    Err(error) => self.goal_notice(Kind::Warning, error),
                },
            },
            Command::Clear => match self.goal_observer.clear() {
                Ok(true) => self.goal_notice(Kind::Notice, "Goal cleared · the conversation stays"),
                Ok(false) => self.no_goal(),
                Err(error) => self.goal_notice(Kind::Warning, error),
            },
        }
        self.refresh_goal();
    }

    fn propose_goal(&mut self, submitted: &str, objective: &str) {
        let proposed = self.archive.redactor.text(objective);
        match self.goal_observer.current() {
            Some(current) if current.objective == proposed => {
                self.goal_notice(Kind::Warning, "Same objective · nothing to replace");
            }
            Some(current) => {
                self.state.goal_confirmation = Some(Confirmation::new(
                    Origin::User {
                        command: submitted.into(),
                        revision: current.revision,
                    },
                    &current.redacted(&self.archive.redactor),
                    &proposed,
                    None,
                ));
            }
            None => match self.goal_observer.create(objective) {
                Ok(goal) => {
                    self.goal_notice(Kind::Notice, format!("Goal started · {}", goal.objective))
                }
                Err(error) => self.goal_notice(Kind::Warning, error),
            },
        }
    }

    fn pause_goal(&mut self) {
        match self.goal_observer.pause("by you") {
            Ok(true) => {
                self.stop_turn(None);
                self.goal_notice(Kind::Notice, "Goal paused · /goal resume continues");
            }
            Ok(false) => match self.goal_observer.current() {
                Some(goal) => self.goal_notice(
                    Kind::Warning,
                    format!(
                        "Goal not running · it is {}",
                        goal.status.label().to_lowercase()
                    ),
                ),
                None => self.no_goal(),
            },
            Err(error) => self.goal_notice(Kind::Warning, error),
        }
    }

    fn no_goal(&mut self) {
        self.goal_notice(Kind::Warning, "No goal · /goal <text> sets one");
    }

    pub(super) fn goal_notice(&mut self, kind: Kind, text: impl AsRef<str>) {
        self.state
            .notify(Feedback::result(kind, self.archive.redactor.text(text.as_ref())).about_goal());
    }

    /// An actual stop is different from dismissing a proposal or closing a sheet.
    pub(super) fn pause_goal_for_stop(&mut self, reason: &str, announce: bool) {
        match self.goal_observer.pause(reason) {
            Ok(true) if announce => {
                self.goal_notice(Kind::Notice, "Goal paused · /goal resume continues");
            }
            Ok(_) => {}
            Err(error) => self.goal_notice(Kind::Error, error),
        }
        self.refresh_goal();
    }

    pub(super) fn back_from_goal_replacement(&mut self) {
        if self
            .state
            .goal_confirmation
            .as_ref()
            .is_some_and(|shown| !shown.is_model())
        {
            self.decide_goal(Decision::Close);
        }
    }

    fn decide_goal(&mut self, decision: Decision) {
        let Some(shown) = self
            .state
            .goal_confirmation
            .take_if(|shown| decision == Decision::Close || shown.accepting_input)
        else {
            return;
        };
        let launch_status = shown.status;
        let result = match shown.origin {
            Origin::User {
                command: submitted,
                revision,
            } => {
                if matches!(decision, Decision::Close) {
                    // Submitting the command normally empties the composer. If it
                    // came from an edited history recall, keep the restored draft.
                    if self.state.editor.prompt().is_empty() {
                        self.state
                            .editor
                            .set(crate::attachments::Prompt::plain(submitted));
                        self.edited();
                        self.capture_input();
                    }
                    return;
                }
                if !matches!(decision, Decision::Replace) {
                    return;
                }
                let arguments = submitted
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .map_or("", |(_, rest)| rest);
                let Command::Set(objective) = command(arguments) else {
                    unreachable!("replacement command")
                };
                self.goal_observer
                    .replace(revision, objective)
                    .map(|goal| goal.status)
            }
            Origin::Model(id) => self
                .goal_observer
                .answer(&id, decision)
                .map(|()| launch_status),
        };
        match result {
            Ok(status) if matches!(decision, Decision::Replace) => self.goal_notice(
                Kind::Notice,
                if status == Status::Active {
                    "Goal replaced · work continues toward it"
                } else {
                    "Goal replaced · stays paused · /goal resume starts it"
                },
            ),
            Ok(_) => {}
            Err(error) => self.goal_notice(Kind::Warning, error),
        }
        self.refresh_goal();
    }

    pub(super) fn start_goal_continuation(&mut self) -> bool {
        if !self.idle()
            || self.state.queue.has_queued()
            || self.state.selector.is_some()
            || self.state.information.is_some()
            || self.state.quitting.is_some()
            || self.state.question.is_some()
            || self.state.permission.is_some()
            || self.state.goal_confirmation.is_some()
            || self
                .agent
                .as_ref()
                .is_none_or(|agent| !agent.can_continue_goal())
        {
            return false;
        }
        if self.state.notice.as_ref().is_some_and(|notice| {
            notice.about_goal
                && (notice.text.starts_with("Goal started ·") || notice.text == "Goal resumed")
        }) {
            self.state.clear_notice();
        }
        // Use the ordinary turn machinery; this request also carries any waiting receipts.
        self.state.begin_process_turn();
        self.state.activity = Some(Activity::new());
        self.state.backend_failure = None;
        let turn = self
            .state
            .goal
            .as_ref()
            .map_or(1, |goal| goal.turns.saturating_add(1));
        self.state.notify(
            Feedback::progress(
                Kind::Notice,
                format!("Continuing toward the goal · turn {turn}"),
            )
            .about_goal(),
        );
        let worker = Worker::continue_goal(self.hold());
        self.run_worker(worker);
        true
    }
}
