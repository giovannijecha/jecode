use super::Agent;
use crate::{
    backend::{Backend, Charges, Routing},
    effort::Effort,
    sessions::{Document, Handle, Input},
};

impl Agent {
    fn connection(
        &self,
        backend: &str,
        model: String,
        effort: Effort,
        routing: Routing,
    ) -> Result<Box<dyn Backend>, String> {
        let services = self
            .accounts
            .get(backend)
            .ok_or_else(|| format!("Backend {backend} has no configured account"))?;
        let mut client = services.create(model)?;
        if backend == self.backend_id() && client.model() == self.model() {
            client.clone_routing_from(self.client.as_ref());
        }
        client.set_effort(effort);
        client.set_routing(routing);
        client.set_cancellation(self.cancellation.clone());
        client.set_delegation(!self.child);
        Ok(client)
    }

    fn selection_routing(&self, backend: &str, model: &str) -> Routing {
        match &self.routing_preferences {
            Some(preferences) => preferences
                .get(&(backend.into(), model.into()))
                .cloned()
                .unwrap_or(Routing::Auto),
            None => Routing::Default,
        }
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
        let routing = self.selection_routing(backend, &model);
        let client = self.connection(backend, model.clone(), effort, routing.clone())?;
        self.stop_naming()?;
        self.save_session()?;
        let system = self.initial_system_message();
        let next = if let Some(old) = &self.persistence {
            let input = old.snapshot().input;
            let mut document = Document::new(self.tools.root().to_path_buf(), model, effort)?;
            document.mode = Some(if self.child {
                self.modes.current()
            } else {
                self.modes.default_mode()
            });
            document.backend = backend.into();
            document.routing = routing;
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
            Some(next)
        } else {
            None
        };
        let temporary = next
            .as_ref()
            .map(|handle| handle.store().temporary_area(&handle.id()))
            .transpose()?;
        self.collaboration.stop_all();
        self.questions.bind(self.archive(), None);
        self.client = client;
        self.redactor.include(self.client.redactor());
        self.tools.include_credentials(self.redactor.clone());
        self.tools.stop_processes();
        self.clear_with_system(system);
        self.persistence = next;
        self.bind_modes();
        self.bind_goals();
        self.sync_conversation();
        self.collaboration
            .bind(self.archive(), self.persistence.clone())?;
        self.questions
            .bind(self.archive(), self.persistence.clone());
        self.collaboration_seen = 0;
        if let Some(handle) = &self.persistence {
            self.tools.configure_output_store(
                handle
                    .store()
                    .outputs(&handle.id(), self.redactor.clone())?,
            );
        }
        if let Some(temporary) = temporary {
            self.tools.configure_temporary(temporary);
        }
        Ok(())
    }

    pub fn resume(&mut self, id: &str) -> Result<String, String> {
        self.resume_with_backend(id, None)
    }

    /// Restore a conversation with a prepared replacement only when its saved
    /// provider is no longer configured. Ordinary resumes keep their route.
    pub fn resume_with_backend(
        &mut self,
        id: &str,
        mut replacement: Option<Box<dyn Backend>>,
    ) -> Result<String, String> {
        let current = self
            .persistence
            .as_ref()
            .ok_or("Session storage is unavailable")?;
        if current.id() == id {
            return Err("This session is already open".into());
        }
        self.save_session()?;
        let (handle, status) = Handle::open(current.store(), id, self.redactor.clone())?;
        let document = handle.snapshot();
        let unselected = document.model.is_none();
        let unavailable = !self.has_backend(&document.backend);
        let mut used_replacement = false;
        let saved_backend = document.backend.clone();
        let saved_model = document.model.clone();
        let client = document
            .model
            .as_ref()
            .map(|model| {
                self.connection(
                    &document.backend,
                    model.clone(),
                    document.effort,
                    document.routing.clone(),
                )
                .or_else(|error| {
                    if unavailable {
                        let mut selected = replacement.take().ok_or(error)?;
                        // Bound to this agent as `connection` binds its clients.
                        selected.set_cancellation(self.cancellation.clone());
                        selected.set_delegation(!self.child);
                        used_replacement = true;
                        Ok(selected)
                    } else {
                        Err(error)
                    }
                })
            })
            .transpose()?;
        self.stop_naming()?;
        // Stage every fallible part of restore against the target's own history.
        // A failed resume must not replace the live session, mode or workers.
        let mut archive = self.archive();
        let selected = client.as_deref().unwrap_or(self.client.as_ref());
        archive.backend = selected.id().into();
        archive.model = selected.model().into();
        archive.effort = selected.effort().name().into();
        archive.redactor.include(selected.redactor());
        archive.messages = std::sync::Arc::new(std::sync::Mutex::new(document.messages));
        archive.events = std::sync::Arc::new(std::sync::Mutex::new(document.events));
        let temporary = handle.store().temporary_area(&document.id)?;
        let outputs = handle
            .store()
            .outputs(&document.id, archive.redactor.clone())?;
        let restored = crate::collaboration::Observer::default();
        let reclaimed = restored.bind(archive.clone(), Some(handle.clone()))?;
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
                &selected.routing(),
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
        *self.charges.lock().unwrap() = Charges::default();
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
        self.persistence = Some(handle);
        self.bind_modes();
        self.bind_goals();
        self.sync_conversation();
        self.collaboration.adopt_restored(restored);
        self.questions
            .bind(self.archive(), self.persistence.clone());
        if used_replacement {
            self.register_backend(self.client.services());
        }
        self.collaboration_seen = if self.has_open_collaboration_report() {
            0
        } else {
            self.collaboration.latest_return_sequence()
        };
        self.tools.configure_output_store(outputs);
        self.tools.configure_temporary(temporary);
        Ok(match reclaimed {
            Some(note) => format!("{status} {note}"),
            None => status,
        })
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
        let routing = self.selection_routing(backend, &model);
        let client = self.connection(backend, model.clone(), effort, routing.clone())?;
        let store = current.store();
        let mut document = Document::new(self.tools.root().to_path_buf(), model, effort)?;
        document.mode = Some(if self.child {
            self.modes.current()
        } else {
            self.modes.default_mode()
        });
        document.backend = backend.into();
        document.routing = routing;
        document.input = current.snapshot().input;
        document.input.history.clear();
        document.input.question = None;
        let temporary = store.temporary_area(&document.id)?;
        let outputs = store.outputs(&document.id, self.redactor.clone())?;
        let next = Handle::new(store, document, self.redactor.clone());
        let live_attachments = next.snapshot().input.attachment_ids();
        self.stop_naming()?;
        self.collaboration.stop_all();
        self.tools.stop_browsers();
        let report = current.delete(&live_attachments, || self.tools.stop_processes())?;
        self.client = client;
        self.redactor.include(self.client.redactor());
        self.tools.include_credentials(self.redactor.clone());
        self.clear();
        self.cancellation.reset();
        self.persistence = Some(next);
        self.bind_modes();
        self.bind_goals();
        self.sync_conversation();
        self.collaboration
            .bind(self.archive(), self.persistence.clone())?;
        self.collaboration_seen = 0;
        self.tools.configure_output_store(outputs);
        self.questions
            .bind(self.archive(), self.persistence.clone());
        self.tools.configure_temporary(temporary);
        Ok((report, true))
    }
}
