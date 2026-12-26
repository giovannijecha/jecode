use super::{Agent, ProcessResume};
use crate::{
    backend::Backend,
    effort::Effort,
    mode::Mode,
    sessions::{Document, Handle, Input},
    tools::Tools,
};

/// Resolve both tool stores against the same session before releasing the
/// previous conversation's workers. No fallible path lookup during binding.
pub(super) struct SessionResources {
    handle: Handle,
    temporary: crate::scratch::Area,
    outputs: crate::output::Store,
}

impl SessionResources {
    pub(super) fn prepare(
        handle: Handle,
        redactor: crate::redact::Redactor,
    ) -> Result<Self, String> {
        let store = handle.store();
        let id = handle.id();
        Ok(Self {
            handle,
            temporary: store.temporary_area(&id)?,
            outputs: store.outputs(&id, redactor)?,
        })
    }
}

impl Agent {
    /// Archive the launch profile before session binding journals any mode override.
    pub(crate) fn for_run(
        client: Box<dyn Backend>,
        tools: Tools,
        launch_mode: Mode,
        resume: ProcessResume,
    ) -> Self {
        let mut agent = Self::unbound(client, tools);
        agent.process_resume = resume;
        agent.clear_with_system(agent.initial_system_message(launch_mode));
        agent
    }

    #[cfg(test)]
    pub fn with_backend(client: Box<dyn Backend>, tools: Tools) -> Self {
        Self::for_run(client, tools, Mode::Inspect, ProcessResume::Automatic)
    }

    #[cfg(test)]
    pub fn new<B: Backend + 'static>(client: B, tools: Tools) -> Self {
        // General test fixtures exercise unrestricted tool execution.
        let agent = Self::for_run(
            Box::new(client),
            tools,
            Mode::Full,
            ProcessResume::Automatic,
        );
        agent.modes.set_default(Mode::Full);
        agent.modes.set(Mode::Full).unwrap();
        agent
    }

    pub(super) fn new_session_mode(&self) -> Mode {
        if self.child {
            self.modes.current()
        } else {
            self.modes.default_mode()
        }
    }

    /// Bind observers to the installed history. Resume validates collaborators
    /// before the switch, so adoption must not reload them or repeat receipts.
    pub(super) fn bind_conversation(
        &mut self,
        session: Option<SessionResources>,
        restored: Option<crate::collaboration::Observer>,
    ) -> Result<(), String> {
        self.persistence = session.map(|session| {
            self.tools.configure_output_store(session.outputs);
            self.tools.configure_temporary(session.temporary);
            session.handle
        });
        let archive = self.archive();
        if !self.child {
            self.modes.bind(archive.clone(), self.persistence.clone());
        }
        self.client.set_conversation(self.conversation_key());
        if let Some(restored) = restored {
            self.collaboration.adopt_restored(restored);
            self.collaboration_seen = if self.has_open_collaboration_report() {
                0
            } else {
                self.collaboration.latest_return_sequence()
            };
        } else {
            self.collaboration
                .bind(archive.clone(), self.persistence.clone())?;
            self.collaboration_seen = 0;
        }
        self.questions.bind(archive, self.persistence.clone());
        Ok(())
    }

    fn connection(
        &self,
        backend: &str,
        model: String,
        effort: Effort,
    ) -> Result<Box<dyn Backend>, String> {
        let services = self
            .accounts
            .get(backend)
            .ok_or_else(|| format!("Backend {backend} has no configured account"))?;
        let mut client = services.create(model)?;
        client.set_effort(effort);
        client.set_cancellation(self.cancellation.clone());
        client.set_delegation(!self.child);
        Ok(client)
    }

    #[cfg(test)]
    pub fn start_new(&mut self, model: String, effort: Effort) -> Result<(), String> {
        self.start_new_selection(self.backend_id(), model, effort)
    }

    /// New conversations use the selected account; live resources end with the old one.
    pub fn start_new_selection(
        &mut self,
        backend: &str,
        model: String,
        effort: Effort,
    ) -> Result<(), String> {
        let client = self.connection(backend, model.clone(), effort)?;
        self.save_session()?;
        let mode = self.new_session_mode();
        let system = self.initial_system_message(mode);
        let mut redactor = self.redactor.clone();
        redactor.include(client.redactor());
        let next = if let Some(old) = &self.persistence {
            let input = old.snapshot().input;
            let mut document = Document::new(self.tools.root().to_path_buf(), model, effort)?;
            document.mode = Some(mode);
            document.backend = backend.into();
            document.input = input.clone();
            document.input.question = None;
            document.messages = vec![system.clone()];
            let next = Handle::new(old.store(), document, self.redactor.clone());
            next.flush()?;
            old.input(Input {
                history: input.history.clone(),
                question: input.question.clone(),
                ..Input::default()
            });
            if let Err(error) = old.flush() {
                old.input(input);
                return Err(error);
            }
            Some(SessionResources::prepare(next, redactor.clone())?)
        } else {
            None
        };
        self.collaboration.stop_all();
        self.questions.bind(self.archive(), None);
        self.client = client;
        self.redactor = redactor;
        self.tools.include_credentials(self.redactor.clone());
        self.tools.stop_processes();
        self.clear_with_system(system);
        self.bind_conversation(next, None)
    }

    pub fn resume(&mut self, id: &str) -> Result<String, String> {
        self.resume_with_backend(id, |_, _, _| Ok(None))
    }

    /// Ask for a replacement only if the saved provider is no longer configured.
    pub fn resume_with_backend(
        &mut self,
        id: &str,
        fallback: impl FnOnce(&str, &str, Effort) -> Result<Option<Box<dyn Backend>>, String>,
    ) -> Result<String, String> {
        let current = self
            .persistence
            .as_ref()
            .ok_or("Session storage is unavailable")?;
        if current.id() == id {
            return Err("This session is already open".into());
        }
        self.save_session()?;
        let mut replacement = None;
        let (handle, status) =
            Handle::open_checked(current.store(), id, self.redactor.clone(), |saved| {
                if let Some(model) = &saved.model
                    && !self.has_backend(&saved.backend)
                {
                    replacement = fallback(&saved.backend, model, saved.effort)?;
                }
                Ok(())
            })?;
        let document = handle.snapshot();
        let unselected = document.model.is_none();
        let used_replacement = replacement.is_some();
        let saved_backend = document.backend.clone();
        let saved_model = document.model.clone();
        let client = if let Some(mut selected) = replacement {
            selected.set_cancellation(self.cancellation.clone());
            selected.set_delegation(!self.child);
            Some(selected)
        } else {
            document
                .model
                .as_ref()
                .map(|model| self.connection(&document.backend, model.clone(), document.effort))
                .transpose()?
        };
        // Stage every fallible part of restore against the target's own history.
        // A failed resume must not replace the live session, mode or workers.
        let mut archive = self.archive();
        let selected = client.as_deref().unwrap_or(self.client.as_ref());
        archive.backend = selected.id().into();
        archive.model = selected.model().into();
        archive.effort = selected.effort();
        archive.redactor.include(selected.redactor());
        archive.messages = std::sync::Arc::new(std::sync::Mutex::new(document.messages));
        archive.events = std::sync::Arc::new(std::sync::Mutex::new(document.events));
        let session = SessionResources::prepare(handle.clone(), archive.redactor.clone())?;
        let restored = crate::collaboration::Observer::default();
        restored.bind(archive.clone(), Some(handle.clone()))?;
        let mut context = document.context;
        let mut compatible_from = document.compatible_from;
        if used_replacement {
            compatible_from = archive.messages.lock().unwrap().len();
            context.reset_usage();
            context.summary_output_tokens = 0;
            archive
                .events
                .lock()
                .unwrap()
                .push(crate::json::Value::object([
                    ("type", crate::json::Value::string("backend_changed")),
                    ("from_backend", crate::json::Value::string(saved_backend)),
                    ("from_model", crate::json::Value::optional(saved_model)),
                    ("backend", crate::json::Value::string(selected.id())),
                    ("model", crate::json::Value::string(selected.model())),
                    ("after_message", crate::json::Value::number(compatible_from)),
                ]));
        }
        if unselected || used_replacement {
            handle.checkpoint(
                &archive,
                compatible_from,
                &context,
                selected.has_model(),
                crate::sessions::Stage::Selection,
            )?;
        }

        self.collaboration.stop_all();
        self.questions.bind(self.archive(), None);
        if let Some(client) = client {
            self.client = client;
        }
        self.redactor = archive.redactor;
        self.tools.include_credentials(self.redactor.clone());
        *self.accounting.get_mut().unwrap() = super::backend::Accounting::default();
        self.tools.stop_processes();
        self.messages = archive.messages;
        self.rebuild_used_skills();
        self.events = archive.events;
        self.compatible_from = compatible_from;
        self.context = context;
        let calibration = self.context.calibration;
        self.context.reset_projection();
        self.context.calibration = calibration;
        self.prepared = None;
        self.project_instructions.clear();
        self.instruction_scope.reset();
        self.cancellation.reset();
        self.bind_conversation(Some(session), Some(restored))?;
        if used_replacement {
            self.register_backend(self.client.services());
        }
        Ok(status)
    }

    #[cfg(test)]
    pub(crate) fn delete_session(
        &mut self,
        id: &str,
        model: String,
        effort: Effort,
    ) -> Result<(crate::sessions::DeleteReport, bool), String> {
        self.delete_session_selection(id, self.backend_id(), model, effort)
    }

    pub(crate) fn delete_session_selection(
        &mut self,
        id: &str,
        backend: &str,
        model: String,
        effort: Effort,
    ) -> Result<(crate::sessions::DeleteReport, bool), String> {
        let current = self
            .persistence
            .clone()
            .ok_or("Session storage is unavailable")?;
        if current.id() != id {
            return current.store().delete(id).map(|report| (report, false));
        }
        if self.prepared.is_some() || current.active() {
            return Err("Session deletion is available only when the turn is ready".into());
        }
        let client = self.connection(backend, model.clone(), effort)?;
        let store = current.store();
        let mut document = Document::new(self.tools.root().to_path_buf(), model, effort)?;
        let mode = self.new_session_mode();
        document.mode = Some(mode);
        document.backend = backend.into();
        document.input = current.snapshot().input;
        document.input.history.clear();
        document.input.question = None;
        let live_attachments = document.input.attachment_ids();
        let next = Handle::new(store, document, self.redactor.clone());
        let session = SessionResources::prepare(next, self.redactor.clone())?;
        self.collaboration.stop_all();
        self.tools.stop_browsers();
        let report = current.delete(&live_attachments, || self.tools.stop_processes())?;
        self.client = client;
        self.redactor.include(self.client.redactor());
        self.tools.include_credentials(self.redactor.clone());
        self.clear_with_system(self.initial_system_message(mode));
        self.cancellation.reset();
        self.bind_conversation(Some(session), None)?;
        Ok((report, true))
    }
}
