use super::{Agent, ProcessResume};
use crate::{
    backend::{Backend, Services},
    effort::Effort,
    json::Value,
    mode::Mode,
    sessions::{Document, Handle, Input, Stage},
    tools::Tools,
};

#[derive(Default)]
pub(crate) struct ResumeOptions {
    pub client: Option<Box<dyn Backend>>,
    pub effort: Option<Effort>,
    pub mode: Option<Mode>,
    pub summary: Option<String>,
    pub carry_attachments: std::collections::BTreeSet<String>,
}

/// Resolve both tool stores against the same session before releasing the
/// previous conversation's workers. No fallible path lookup during binding.
pub(super) struct SessionResources {
    handle: Handle,
    attachments: crate::attachments::Pool,
    temporary: crate::scratch::Area,
    outputs: crate::output::Store,
}

impl SessionResources {
    /// A failed checkpoint must not strand provisional copies or discard assets
    /// that already belonged to the target (including retained collaborators).
    fn with_draft_assets<T>(
        &self,
        source: &Handle,
        ids: &std::collections::BTreeSet<String>,
        commit: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if ids.is_empty() {
            return commit();
        }
        let copied = source
            .store()
            .attachments(&source.id())
            .copy_assets_to(&self.attachments, ids)
            .map_err(|error| format!("Could not carry draft attachments: {error}"))?;
        commit().inspect_err(|_| {
            let directory = self.handle.store().session_directory(&self.handle.id());
            let _ = self.attachments.discard_unreferenced(&directory, &copied);
        })
    }

    pub(super) fn prepare(
        handle: Handle,
        redactor: crate::redact::Redactor,
    ) -> Result<Self, String> {
        let store = handle.store();
        let id = handle.id();
        Ok(Self {
            attachments: store.attachments(&id).with_redactor(redactor.clone()),
            temporary: store.temporary_area(&id)?,
            outputs: store.outputs(&id, redactor)?,
            handle,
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
            self.tools.configure_attachments(session.attachments);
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
            self.collaboration
                .adopt_restored(restored, self.persistence.clone());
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
            document.input = Input {
                history: Vec::new(),
                ..input.clone()
            };
            let carry = document.input.attachment_ids();
            document.messages = vec![system.clone()];
            let next = Handle::new(old.store(), document, redactor.clone())
                .with_account_mask(self.account_mask.clone());
            let session = SessionResources::prepare(next, redactor.clone())?;
            session
                .with_draft_assets(old, &carry, || session.handle.flush_transferred_input(old))?;
            old.input(Input {
                history: input.history.clone(),
                ..Input::default()
            });
            if let Err(error) = old.flush() {
                old.input(input);
                return Err(error);
            }
            Some(session)
        } else {
            None
        };
        self.collaboration.stop_all();
        self.tools.stop_processes();
        self.install_fresh_session(client, redactor, system, next)
    }

    fn install_fresh_session(
        &mut self,
        client: Box<dyn crate::backend::Backend>,
        redactor: crate::redact::Redactor,
        system: Value,
        next: Option<SessionResources>,
    ) -> Result<(), String> {
        self.client = client;
        self.redactor = redactor;
        self.tools.include_credentials(self.redactor.clone());
        self.clear_with_system(system);
        self.cancellation.reset();
        self.bind_conversation(next, None)
    }

    #[cfg(test)]
    pub fn resume(&mut self, id: &str) -> Result<String, String> {
        self.resume_with_options(id, |_, _| Ok(ResumeOptions::default()))
            .map(|(status, _)| status)
    }

    /// Resolve launch overrides against the same leased history that will be
    /// installed. A rejected selection must not restore workers or save recovery.
    pub(crate) fn resume_with_options(
        &mut self,
        id: &str,
        choose: impl FnOnce(
            &Document,
            Option<(&dyn Backend, Services)>,
        ) -> Result<ResumeOptions, String>,
    ) -> Result<(String, Option<String>), String> {
        let current = self
            .persistence
            .as_ref()
            .ok_or("Session storage is unavailable")?;
        if current.id() == id {
            return Err("This session is already open".into());
        }
        self.save_session()?;
        let (handle, status) = Handle::prepare_resume(current.store(), id, self.redactor.clone())?;
        let handle = handle.with_account_mask(self.account_mask.clone());
        let document = handle.snapshot();
        let unselected = document.model.is_none();
        let saved = document
            .model
            .as_ref()
            .filter(|_| self.has_backend(&document.backend))
            .map(|model| self.connection(&document.backend, model.clone(), document.effort))
            .transpose()?;
        let previous = if unselected {
            Some(self.client.as_ref())
        } else {
            saved.as_deref()
        };
        let ResumeOptions {
            mut client,
            effort,
            mode,
            summary,
            carry_attachments,
        } = choose(
            &document,
            previous.map(|client| {
                let services = if unselected {
                    self.services()
                } else {
                    client.services()
                };
                (client, services)
            }),
        )?;
        let changed_account = client.as_ref().is_some_and(|next| {
            previous.is_none_or(|old| old.id() != next.id() || old.account() != next.account())
        });
        if let Some(client) = &mut client {
            if let Some(effort) = effort {
                client.set_effort(effort);
            }
            client.set_cancellation(self.cancellation.clone());
            client.set_delegation(!self.child);
            client.set_conversation(
                self.parent_conversation
                    .clone()
                    .or_else(|| Some(handle.id())),
            );
            if changed_account || previous.is_some_and(Backend::needs_configuration) {
                let mut redactor = self.redactor.clone();
                redactor.include(client.redactor());
                client.prepare().map_err(|error| redactor.text(&error))?;
            }
        }
        let selected = client
            .as_deref()
            .or(previous)
            .ok_or_else(|| format!("Backend {} has no configured account", document.backend))?;
        let effort = effort.unwrap_or_else(|| selected.effort());
        let changed_model =
            changed_account || previous.is_some_and(|old| old.model() != selected.model());
        let changed_effort = previous.is_some_and(|old| old.effort() != effort);
        let mode = mode.filter(|mode| *mode != document.current_mode());

        // Stage every fallible part of restore against the target's own history.
        // A failed resume must not replace the live session, mode or workers.
        let mut archive = self.archive();
        archive.backend = selected.id().into();
        archive.model = selected.model().into();
        archive.effort = effort;
        archive.redactor.include(selected.redactor());
        archive.messages = std::sync::Arc::new(std::sync::Mutex::new(document.messages));
        archive.events = std::sync::Arc::new(std::sync::Mutex::new(document.events));
        let session = SessionResources::prepare(handle.clone(), archive.redactor.clone())?;
        let restored = crate::collaboration::Observer::default();
        // Stage interrupted collaborator receipts with the other recovery data.
        restored.bind(archive.clone(), None)?;
        let mut context = document.context;
        let mut compatible_from = document.compatible_from;
        let after_message = archive.messages.lock().unwrap().len();
        if changed_model {
            compatible_from = after_message;
            context.reset_usage();
            if previous.is_none_or(Backend::has_model) {
                archive.events.lock().unwrap().push(Value::object([
                    ("type", Value::string("backend_changed")),
                    (
                        "from_backend",
                        Value::string(previous.map_or(document.backend.as_str(), |old| old.id())),
                    ),
                    (
                        "from_model",
                        Value::optional(previous.map(Backend::model).or(document.model.as_deref())),
                    ),
                    ("backend", Value::string(selected.id())),
                    ("model", Value::string(selected.model())),
                    ("after_message", Value::number(after_message)),
                ]));
            }
        }
        if changed_model || changed_effort {
            context.summary_output_tokens = 0;
        }
        if let Some(mode) = mode {
            archive
                .events
                .lock()
                .unwrap()
                .push(mode.event(Some(after_message)));
        }
        // Publish the recovery and its overrides together, before replacing
        // any of the active conversation's state. Discard the handle on error.
        session.with_draft_assets(current, &carry_attachments, || {
            handle.checkpoint(
                &archive,
                compatible_from,
                &context,
                selected.has_model(),
                Stage::Preserve,
            )
        })?;

        let client = client.or(saved);
        self.collaboration.stop_all();
        if let Some(client) = client {
            self.client = client;
        }
        self.client.set_effort(effort);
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
        if changed_account {
            self.register_backend(self.client.services());
        }
        Ok((status, summary))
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
        let live_attachments = document.input.attachment_ids();
        let mut redactor = self.redactor.clone();
        redactor.include(client.redactor());
        let next = Handle::new(store.clone(), document, redactor.clone())
            .with_account_mask(self.account_mask.clone());
        let session = SessionResources::prepare(next, redactor.clone())?;
        let mut report = session.with_draft_assets(&current, &live_attachments, || {
            self.collaboration.stop_all();
            self.tools.stop_browsers();
            current.delete(&live_attachments, || self.tools.stop_processes())
        })?;
        // Until deletion commits, the old composer must still have its originals.
        if !live_attachments.is_empty() && !store.is_shared_attachments() {
            let pool = store.attachments(id);
            let released: Vec<_> = live_attachments.into_iter().collect();
            if pool
                .discard_unreferenced(&store.session_directory(id), &released)
                .is_err()
            {
                report.kept.push(pool.directory().to_owned());
            }
        }
        self.install_fresh_session(
            client,
            redactor,
            self.initial_system_message(mode),
            Some(session),
        )?;
        Ok((report, true))
    }
}
