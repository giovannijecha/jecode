use super::{
    App, Feedback, Kind,
    drafts::History,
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
        let waker = self.terminal.as_ref().map(super::terminal::Terminal::waker);
        self.deletion_job = Some(Job {
            task: thread::spawn(move || {
                let result = agent.delete_session_selection(&selected, &backend, model, effort);
                if let Some(waker) = waker {
                    waker.wake();
                }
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
        self.watch_autosave();
        self.archive = agent.archive();
        self.agent = Some(agent);
        self.refresh_context();
        match result {
            Ok((report, current)) => {
                if current {
                    self.cancel_copy();
                    self.state.clear_conversation(true);
                    self.reset_agents_observer();
                    self.state.history = History::default();
                    self.edited();
                    self.pending_command = None;
                    self.save_error = None;
                    self.state.effort = self.agent.as_ref().unwrap().effort().name().into();
                    self.renderer.reset((self.state.width, self.state.height));
                }
                self.saved_sessions.retain(|entry| entry.id != job.id);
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
                // The picker notice is only one row; keep the full path readable
                // in the scrollable transcript without adding a model message.
                self.state.diagnostic(&error);
                self.state.notify(Feedback::result(Kind::Error, &error));
            }
        }
        self.refresh_sessions();
        self.state.status = "Ready".into();
        self.state.changed();
        self.capture_input();
        self.persist_input(true);
        Ok(true)
    }

    fn refresh_sessions(&mut self) {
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
            && let Purpose::Sessions { launch: next, .. } = &mut menu.purpose
        {
            *next = launch.clone();
        }
        menu.searchable |= previous.searchable;
        menu.editor = previous.editor;
        menu.refresh();
        menu.selected = previous.selected.min(menu.filtered.len().saturating_sub(1));
        self.state.selector = Some(menu);
    }
}
