use super::{Agent, lifecycle::SessionResources};
use crate::{
    json::Value,
    sessions::{Document, Handle, Stage, Store},
};
use std::path::Path;

impl Agent {
    pub fn enable_sessions(&mut self, home: &Path) -> Result<(), String> {
        self.enable_sessions_with_attachments(home, None)
    }

    pub(super) fn enable_sessions_with_attachments(
        &mut self,
        home: &Path,
        parent_attachments: Option<(&Store, &str)>,
    ) -> Result<(), String> {
        if self.persistence.is_none() {
            self.skills.configure(home);
            self.tools.configure_browser_profiles(home);
            let mut store = Store::new(home.to_path_buf(), self.tools.root())?;
            if let Some((parent, parent_id)) = parent_attachments {
                store.share_attachments(parent, parent_id);
            }
            let mut document = Document::new(
                self.tools.root().to_path_buf(),
                if self.has_model() {
                    self.model().into()
                } else {
                    String::new()
                },
                self.effort(),
            )?;
            document.mode = Some(self.new_session_mode());
            document.backend = self.backend_id().into();
            let handle = Handle::new(store, document, self.redactor.clone())
                .with_account_mask(self.account_mask.clone());
            let session = SessionResources::prepare(handle, self.redactor.clone())?;
            self.context.reset_projection();
            self.bind_conversation(Some(session), None)?;
            self.checkpoint(Stage::Preserve)?;
        }
        Ok(())
    }

    /// Copies files into the session attachment pool, all or none.
    pub fn import_attachments(
        &self,
        paths: &[std::path::PathBuf],
    ) -> Result<Vec<crate::attachments::Attachment>, String> {
        let pool = self
            .tools
            .attachments()
            .ok_or("Attachments need session storage, which is unavailable")?;
        let mut imported = Vec::with_capacity(paths.len());
        for path in paths {
            match pool.import_file(path, &self.cancellation) {
                Ok(attachment) => imported.push(attachment),
                Err(error) => {
                    let ids: Vec<String> = imported.into_iter().map(|item| item.id).collect();
                    self.discard_unreferenced_attachments(&ids);
                    return Err(error);
                }
            }
        }
        Ok(imported)
    }

    /// Removes newly imported assets if the current session has not yet saved
    /// a journal referencing them, and prunes empty provisional directories.
    pub(crate) fn discard_unreferenced_attachments(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let Some(pool) = self.tools.attachments() else {
            return;
        };
        let session_dir = self
            .persistence
            .as_ref()
            .map(|handle| handle.store().session_directory(&handle.id()));
        cleanup_unreferenced_attachments(pool, session_dir.as_deref(), ids);
    }

    pub(crate) fn attachments_pool(&self) -> Option<crate::attachments::Pool> {
        self.tools.attachments().cloned()
    }

    pub fn sessions(&self) -> Option<Handle> {
        self.persistence.clone()
    }

    pub(super) fn checkpoint(&self, stage: Stage) -> Result<(), String> {
        match &self.persistence {
            Some(handle) => handle.checkpoint(
                &self.archive(),
                self.compatible_from,
                &self.context,
                self.has_model(),
                stage,
            ),
            None => Ok(()),
        }
    }

    pub fn save_session(&self) -> Result<(), String> {
        self.save_known_completions();
        self.checkpoint(Stage::Preserve)
    }

    pub fn prepare_turn(
        &mut self,
        prompt: impl Into<crate::attachments::Prompt>,
    ) -> Result<(), String> {
        let prompt = prompt.into();
        if prompt.is_empty() {
            return Err("The prompt must not be empty".into());
        }
        if self.prepared.is_some() {
            return Err("A prompt is already prepared".into());
        }
        self.refresh_credential_mask()?;
        if self.needs_configuration() {
            self.client.prepare()?;
        }
        self.refresh_project_instructions()?;
        self.refresh_skills();
        let before = self.messages.lock().unwrap().len();
        let start = Value::object([
            ("type", Value::string("turn_start")),
            ("after_message", Value::number(before)),
        ]);
        self.events.lock().unwrap().push(start.clone());
        self.messages.lock().unwrap().push(prompt.message());
        if let Err(error) = self.checkpoint(Stage::Begin) {
            self.messages.lock().unwrap().truncate(before);
            self.withdraw_event(&start);
            return Err(error);
        }
        self.prepared = Some(prompt);
        Ok(())
    }

    /// Removes an event this agent appended but could not save. Collaborator
    /// receipts can be inserted meanwhile, so a length-based truncation could
    /// drop a saved receipt instead.
    pub(super) fn withdraw_event(&self, event: &Value) {
        let mut events = self.events.lock().unwrap();
        if let Some(index) = events.iter().rposition(|candidate| candidate == event) {
            events.remove(index);
        }
    }

    pub(super) fn record_turn_error(&self, error: &str, partial: &str) {
        let after_message = self.messages.lock().unwrap().len();
        self.events.lock().unwrap().push(Value::object([
            ("type", Value::string("turn_error")),
            ("error", Value::string(self.redact(error))),
            (
                "kind",
                Value::string(if self.cancellation.requested() {
                    "warning"
                } else {
                    "error"
                }),
            ),
            ("partial_text", Value::string(partial)),
            ("after_message", Value::number(after_message)),
        ]));
    }
}

pub(crate) fn cleanup_unreferenced_attachments(
    pool: &crate::attachments::Pool,
    session_dir: Option<&Path>,
    ids: &[String],
) {
    if ids.is_empty() {
        return;
    }
    if let Some(dir) = session_dir {
        let journal = dir.join(crate::storage::layout::JOURNAL);
        if let Ok(bytes) = std::fs::read(&journal) {
            let referenced = crate::attachments::references(&bytes);
            for id in ids {
                if !referenced.contains(id) {
                    let _ = pool.remove_asset(id);
                }
            }
            return;
        }
    }
    for id in ids {
        let _ = pool.remove_asset(id);
    }
    if let Some(dir) = session_dir {
        let _ = std::fs::remove_dir(dir.join(crate::storage::layout::ATTACHMENTS));
        let _ = std::fs::remove_dir(dir);
    }
}
