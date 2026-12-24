use super::{
    App, Feedback, Kind,
    drafts::History,
    information::Information,
    selector::{Purpose, Selector},
};
use crate::{agent::Agent, sessions::DeleteReport};
use std::thread::{self, JoinHandle};

type Outcome = (Agent, Result<(DeleteReport, bool), String>);
pub(super) struct Job {
    task: JoinHandle<Outcome>,
    id: String,
    label: String,
}

impl App {
    pub(super) fn start_delete(&mut self, id: &str) -> Result<(), String> {
        let agent = self
            .agent
            .as_ref()
            .ok_or("Session deletion requires a ready turn")?;
        let (backend, model, effort) = if agent.sessions().is_some_and(|handle| handle.id() == id) {
            if let Err(error) = self.flush_alerts() {
                self.warn(&error);
                return Ok(());
            }
            match self.new_conversation_selection() {
                Ok(selection) => selection,
                Err(notice) => {
                    self.state.notify(notice);
                    return Ok(());
                }
            }
        } else {
            // Deleting another session never creates a replacement connection.
            (
                agent.backend_id().into(),
                agent.model().into(),
                agent.effort(),
            )
        };
        self.capture_input();
        self.cancel_copy();
        let label = self
            .saved_sessions
            .iter()
            .find(|entry| entry.id == id)
            .map_or_else(|| id.to_owned(), crate::sessions::Summary::label);
        let mut agent = self
            .agent
            .take()
            .ok_or("Session deletion requires a ready turn")?;
        let selected = id.to_string();
        self.deletion_job = Some(Job {
            task: thread::spawn(move || {
                let result = agent.delete_session_selection(&selected, &backend, model, effort);
                (agent, result)
            }),
            id: id.into(),
            label,
        });
        if let Some(menu) = &mut self.state.selector
            && let Purpose::Sessions { working, .. } = &mut menu.purpose
        {
            *working = true;
        }
        self.state.status = "Deleting".into();
        // Confirmation submits a new attempt. A sticky error from the last
        // attempt must not outrank a successful retry.
        self.state.sent();
        self.state.changed();
        Ok(())
    }

    pub(super) fn finish_delete(&mut self, wait: bool) -> Result<bool, String> {
        if self
            .deletion_job
            .as_ref()
            .is_none_or(|job| !wait && !job.task.is_finished())
        {
            return Ok(false);
        }
        let job = self.deletion_job.take().unwrap();
        let (agent, result) = job
            .task
            .join()
            .map_err(|_| "Session deletion worker failed".to_string())?;
        self.persistence = agent.sessions();
        self.archive = agent.archive();
        self.agent = Some(agent);
        self.refresh_context();
        let mut failure = None;
        match result {
            Ok((report, current)) => {
                if current {
                    // A final batch can arrive while deletion runs off-thread.
                    // It belongs to the deleted journal, never to its replacement.
                    self.pending_alerts.clear();
                    self.cancel_copy();
                    self.todo_message_len = usize::MAX;
                    self.state.todo_plan = None;
                    self.state.todo_panel = None;
                    self.state.todo_calls = Default::default();
                    self.state.question = None;
                    self.state.ask_panel = None;
                    self.state.ask_draft = None;
                    self.question_observer = self.agent.as_ref().unwrap().questions();
                    self.question_observer.set_available(true);
                    self.state.reset_tool_details();
                    self.state.items.clear();
                    self.reset_agents_observer();
                    self.state.editor = self.state.history.draft(&self.state.editor).clone();
                    self.state.history = History::default();
                    self.edited();
                    self.state.information = None;
                    self.state.activity = None;
                    self.state.ending = None;
                    self.state.generation = self.state.generation.wrapping_add(1);
                    self.pending_command = None;
                    self.save_error = None;
                    self.state.effort = self.agent.as_ref().unwrap().effort().name().into();
                    self.renderer.reset((self.state.width, self.state.height));
                }
                self.saved_sessions.retain(|entry| entry.id != job.id);
                // The startup space no longer offers the deleted conversation.
                let sessions = std::mem::take(&mut self.saved_sessions);
                self.offer_recent(&sessions);
                self.saved_sessions = sessions;
                let text = crate::session::delete::message(&job.label, &report, current);
                self.agent.as_ref().unwrap().record_local_details(
                    &format!("/resume · delete {}", job.id),
                    &text,
                    "notice",
                    &[],
                );
                self.state.notify(Feedback::result(
                    Kind::Notice,
                    self.archive.redactor.text(&text),
                ));
                if let Err(error) = self.agent.as_ref().unwrap().save_session() {
                    let error = self.archive.redactor.text(&format!(
                        "{text} · Autosave failed: {error}. Session kept in memory."
                    ));
                    self.state
                        .notify(Feedback::result(Kind::Error, error.clone()));
                    self.save_error = Some(error);
                }
            }
            Err(error) => {
                let error = self.archive.redactor.text(&error);
                if wait {
                    eprintln!("{error}");
                }
                self.state.notify(Feedback::result(Kind::Error, &error));
                failure = Some((job.id, error));
            }
        }
        self.refresh_sessions(failure);
        self.state.status = "Ready".into();
        self.state.changed();
        self.capture_input();
        self.persist_input(true);
        Ok(true)
    }

    /// Tab in `/resume` opens the last failed deletion, unless a pending
    /// confirmation owns the keys. Returns whether the sheet opened.
    pub(super) fn deletion_details(&mut self) -> bool {
        let Some(menu) = &self.state.selector else {
            return false;
        };
        let Purpose::Sessions {
            failure: Some((id, error)),
            ..
        } = &menu.purpose
        else {
            return false;
        };
        if menu.delete_target().is_some() {
            return false;
        }
        self.state.information = Some(Information::new(
            "Deletion details".into(),
            vec![
                ("Session".into(), id.clone()),
                ("Error".into(), error.clone()),
            ],
        ));
        true
    }

    fn refresh_sessions(&mut self, failure: Option<(String, String)>) {
        let Some(previous) = self.state.selector.take() else {
            return;
        };
        if !matches!(previous.purpose, Purpose::Sessions { .. }) {
            self.state.selector = Some(previous);
            return;
        }
        let current = self.persistence.as_ref().unwrap().id();
        let mut menu = Selector::sessions(&self.saved_sessions, &current);
        if let Purpose::Sessions { launch, .. } = &previous.purpose
            && let Purpose::Sessions {
                launch: next,
                failure: last,
                ..
            } = &mut menu.purpose
        {
            *next = launch.clone();
            *last = failure;
        }
        menu.searchable |= previous.searchable;
        menu.editor = previous.editor;
        menu.refresh();
        menu.selected = previous.selected.min(menu.filtered.len().saturating_sub(1));
        self.state.selector = Some(menu);
    }
}
