//! Session-scoped stores, areas and homes that configure the tools.

use super::{Tools, processes};
use std::path::Path;

impl Tools {
    #[cfg(test)]
    pub fn configure_output(
        &mut self,
        directory: std::path::PathBuf,
        redactor: crate::redact::Redactor,
    ) {
        self.outputs = crate::output::Store::new(directory, redactor);
    }
    #[cfg(test)]
    pub fn configure_session_output(
        &mut self,
        directory: std::path::PathBuf,
        session: &str,
        redactor: crate::redact::Redactor,
    ) -> Result<(), String> {
        self.outputs =
            crate::output::Store::for_session(directory, self.root.clone(), session, redactor)?;
        Ok(())
    }
    pub(crate) fn configure_output_store(&mut self, outputs: crate::output::Store) {
        self.outputs = outputs;
    }
    /// Lets a collaborator read the saved outputs and temporary files of the
    /// agents above it, which its main agent hands it by reference.
    pub(crate) fn inherit_references(&mut self, parent: &Tools) {
        self.outputs.inherit(&parent.outputs);
        self.inherited_temporary = parent
            .temporary
            .iter()
            .chain(&parent.inherited_temporary)
            .map(crate::scratch::Area::share)
            .collect();
    }
    /// The agent's collaborators, whose temporary files it reads.
    pub(crate) fn configure_collaborators(
        &mut self,
        collaborators: crate::collaboration::Observer,
    ) {
        self.collaborators = collaborators;
    }
    pub fn include_credentials(&mut self, redactor: crate::redact::Redactor) {
        self.lsp_redactor.include(redactor.clone());
        self.lsp_runtime
            .include_credentials(self.lsp_redactor.clone());
        self.outputs.include(redactor);
    }

    pub fn configure_attachments(&mut self, pool: crate::attachments::Pool) {
        self.attachments = Some(pool);
    }

    pub fn attachments(&self) -> Option<&crate::attachments::Pool> {
        self.attachments.as_ref()
    }

    /// Stops runtime processes, not the saved session’s persistent launches.
    pub fn stop_processes(&self) {
        self.processes.stop_all();
        self.stop_browsers();
        self.lsp_runtime.shutdown();
    }

    pub fn stop_browsers(&self) {
        self.browsers.stop_all();
    }

    pub fn configure_browser_profiles(&mut self, home: &Path) {
        self.browser_profiles = Some(home.join("browser/profiles"));
    }

    pub fn configure_session_home(&mut self, home: &Path) {
        self.session_home = Some(home.to_path_buf());
    }

    /// Local inspection and stop control for the current conversation's processes.
    pub fn observe_processes(&self, redactor: crate::redact::Redactor) -> processes::Observer {
        self.processes.observer(redactor)
    }

    /// Terminal transitions the model has not seen, for the next request.
    #[cfg(test)]
    pub fn process_completions(
        &self,
        redactor: &crate::redact::Redactor,
    ) -> Vec<processes::Completion> {
        self.processes.completions(redactor)
    }

    /// Root and final updates pending for the model, in one ordered snapshot.
    pub fn process_notices(&self, redactor: &crate::redact::Redactor) -> Vec<processes::Notice> {
        self.processes.pending_notices(redactor)
    }

    /// The model received these completions; they are never sent again.
    pub fn processes_reported(&self, ids: &[String]) {
        self.processes.mark_reported(ids);
    }

    /// A process ended by itself and the model has not been told.
    pub fn process_completion_waiting(&self) -> bool {
        self.processes.completion_waiting()
    }

    /// Settled root exits not yet carried to the model.
    #[cfg(test)]
    pub fn process_root_notices(
        &self,
        redactor: &crate::redact::Redactor,
    ) -> Vec<processes::RootNotice> {
        self.processes.root_notices(redactor)
    }

    pub fn process_roots_reported(&self, ids: &[String]) {
        self.processes.mark_roots_reported(ids);
    }

    pub fn process_root_notice_waiting(&self) -> bool {
        self.processes.root_notice_waiting()
    }

    #[cfg(test)]
    pub fn set_default_wait(&self, wait: std::time::Duration) {
        self.processes.set_default_wait(wait);
    }

    pub fn configure_temporary(&mut self, area: crate::scratch::Area) {
        self.processes.bind_session(area.path().parent().unwrap());
        self.temporary = Some(area);
    }

    pub fn temporary(&self) -> Result<&crate::scratch::Area, String> {
        self.temporary
            .as_ref()
            .ok_or("Session temporary storage is unavailable".into())
    }

    pub fn temporary_instructions(&self) -> String {
        self.temporary
            .as_ref()
            .map_or(String::new(), |area| area.instructions())
    }
}
