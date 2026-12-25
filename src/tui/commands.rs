use super::{App, Feedback, Kind, Worker, activity::Activity, jobs::CatalogPurpose, state::Item};
use crate::{attachments::Prompt, effort::Effort, session::commands};

mod catalog;
mod palette;
#[cfg(test)]
pub(super) use palette::busy_waits;

impl App {
    pub(super) fn help(&mut self) {
        self.state.clear_notice();
        self.state.information = Some(super::information::Information::help());
    }

    pub(super) fn submit(&mut self) -> Result<bool, String> {
        if !self.imports.is_empty() {
            self.warn("Attachments are still importing. Wait before sending your draft.");
            return Ok(false);
        }
        let mut prompt = self.state.editor.prompt();
        // Editing can expose a slash before a folded marker. Never interpret
        // invisible text as local command arguments, even in the busy path.
        if self.state.editor.folded() && prompt.text.trim_start().starts_with('/') {
            self.warn("Remove the folded paste before running a command");
            return Ok(false);
        }
        if prompt.is_empty() {
            if self.state.question.is_some() {
                self.open_ask();
            }
            return Ok(false);
        }
        self.state.sent();
        let turn = self.held.is_some();
        if self.state.suggestions.visible
            && prompt.attachments.is_empty()
            && let Some(chosen) = self.state.suggestions.chosen()
        {
            prompt = Prompt::plain(chosen);
        }
        if prompt.attachments.is_empty()
            && prompt.text.split_whitespace().next().is_some_and(immediate)
        {
            self.state.history.submitted(&mut self.state.editor);
            self.edited();
            self.run_immediate(&prompt.text);
            self.capture_input();
            return Ok(false);
        }
        if turn
            && prompt.attachments.is_empty()
            && prompt.text.split_whitespace().next().is_some_and(menu)
        {
            // A menu opens over the running turn; what it changes waits for it.
            self.state.history.submitted(&mut self.state.editor);
            self.edited();
            self.capture_input();
            return self.dispatch(prompt);
        }
        if self.busy() {
            if let Err(error) = self.state.queue.push(prompt.clone()) {
                self.warn(&error);
                return Ok(false);
            }
            self.state.history.submitted(&mut self.state.editor);
            self.edited();
            // Saving the input records the message, which lets the agent accept it.
            self.capture_input();
            return Ok(false);
        }
        self.state.history.submitted(&mut self.state.editor);
        self.edited();
        self.capture_input();
        self.dispatch(prompt)
    }

    pub(super) fn dispatch(&mut self, prompt: Prompt) -> Result<bool, String> {
        let command = prompt.attachments.is_empty() && prompt.text.trim_start().starts_with('/');
        if command && self.run_immediate(&prompt.text) {
            return Ok(false);
        }
        self.capture_input();
        // Automatic dispatch keeps unread errors; only a submission clears them.
        self.state.clear_notice();
        self.state.information = None;
        if !command {
            let input = self.agent.as_ref().unwrap().input_checkpoint();
            if let Err(error) = self.agent.as_mut().unwrap().prepare_turn(&prompt) {
                self.state.message(Kind::Error, &error);
                self.restore_failed_start(prompt);
                return Ok(false);
            }
            self.state.history.record(&prompt);
            self.capture_input();
            self.refresh_context();
            self.state.begin_tool_turn();
            self.renderer.scroll(super::viewport::Scroll::End);
            let mut submission = super::recovery::Submission::new(input);
            submission.accepted(prompt.clone(), self.state.items.len());
            self.submission = Some(submission);
            self.state
                .message(Kind::User, &self.archive.redactor.text(&prompt.display()));
            self.state.activity = Some(Activity::new());
            self.state.backend_failure = None;
            self.process_auto_resume = true;
            self.collaboration_auto_resume = true;
            self.collaboration_return_pending = false;
            let worker = Worker::start(self.hold(), prompt);
            self.run_worker(worker);
            self.state.status = "Starting...".into();
            return Ok(false);
        }
        let value = prompt.text.trim();
        let (name, arguments) = commands::split(value).unwrap();
        let name = commands::canonical(name).to_ascii_lowercase();
        if name == "/exit" && arguments.is_empty() {
            return Ok(true);
        }
        if name == "/resume" {
            self.capture_input();
            if arguments.is_empty() {
                self.open_sessions();
            } else {
                self.resume_session(arguments);
            }
            return Ok(false);
        }
        if name == "/new" && arguments.is_empty() {
            self.new_conversation();
            return Ok(false);
        }
        self.local_start(value);
        match name.as_str() {
            "/export" if arguments.is_empty() => match self.archive.save() {
                Ok(path) => self.local_finish(
                    Kind::Notice,
                    &format!(
                        "Saved {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    vec![],
                ),
                Err(error) => self.local_finish(Kind::Error, &error, vec![]),
            },
            "/settings" if arguments.is_empty() => {
                self.open_settings();
            }
            "/model" => {
                if !arguments.is_empty()
                    && let Err(error) = crate::config::validate_model(arguments)
                {
                    self.local_finish(Kind::Error, &error, vec![]);
                    return Ok(false);
                }
                if arguments.is_empty() {
                    self.open_model_providers(false);
                } else {
                    self.load_catalog(CatalogPurpose::Models {
                        defaults: false,
                        id: Some(arguments.into()),
                    });
                }
            }
            "/effort" if !self.facts().has_model => self.local_finish(
                Kind::Warning,
                "No model · Choose a model with /model before setting effort",
                vec![],
            ),
            "/effort" => match if arguments.is_empty() {
                Ok(None)
            } else {
                Effort::parse(arguments).map(Some)
            } {
                Ok(Some(Effort::Default)) => {
                    let model = self.facts().model.clone();
                    self.apply_selection(model, Effort::Default, false)
                }
                Ok(Some(effort)) if !self.facts().services.validates_effort() => {
                    let model = self.facts().model.clone();
                    self.apply_selection(model, effort, false)
                }
                Ok(effort) => {
                    let model = self.facts().model.clone();
                    self.load_catalog(CatalogPurpose::Effort {
                        defaults: false,
                        model,
                        effort,
                    })
                }
                Err(error) => self.local_finish(Kind::Error, &error, vec![]),
            },
            _ => self.local_finish(Kind::Error, &commands::unknown(&name), vec![]),
        }
        Ok(false)
    }

    /// Opens a command row. A menu used during a turn reports through notices
    /// instead, so the running turn keeps its rows.
    pub(super) fn local_start(&mut self, command: &str) {
        if self.held.is_some() {
            return;
        }
        self.state.close_tools();
        self.state.changed();
        self.pending_command = Some(self.state.items.len());
        self.state.items.push(Item::Local {
            command: command.into(),
            result: None,
            kind: Kind::Notice,
            details: vec![],
        });
    }

    pub(super) fn local_finish(
        &mut self,
        kind: Kind,
        result: &str,
        details: Vec<(String, String)>,
    ) {
        self.local_finish_with_change(kind, result, details, false);
    }

    pub(super) fn local_finish_change(
        &mut self,
        kind: Kind,
        result: &str,
        details: Vec<(String, String)>,
    ) {
        self.local_finish_with_change(kind, result, details, true);
    }

    fn local_finish_with_change(
        &mut self,
        kind: Kind,
        result: &str,
        details: Vec<(String, String)>,
        change: bool,
    ) {
        let result = self.archive.redactor.text(result);
        let details: Vec<_> = details
            .into_iter()
            .map(|(key, value)| {
                (
                    self.archive.redactor.text(&key),
                    self.archive.redactor.text(&value),
                )
            })
            .collect();
        let mut feedback = Feedback::result(kind, result.clone());
        if change {
            feedback = feedback.change();
        }
        self.state.notify(feedback);
        self.local_finish_quiet(kind, &result, details);
    }

    pub(super) fn local_finish_quiet(
        &mut self,
        kind: Kind,
        result: &str,
        details: Vec<(String, String)>,
    ) {
        let result = self.archive.redactor.text(result);
        if let Some(index) = self.pending_command.take()
            && let Some(Item::Local {
                command,
                result: value,
                kind: current,
                details: rows,
            }) = self.state.items.get_mut(index)
        {
            if let Some(agent) = &self.agent {
                agent.record_local_details(
                    command,
                    &result,
                    match kind {
                        Kind::Error => "error",
                        Kind::Warning => "warning",
                        _ => "notice",
                    },
                    &details,
                );
            }
            *value = Some(result);
            *current = kind;
            *rows = details;
        }
        self.state.changed();
        if self.held.is_none() {
            self.state.status = "Ready".into();
        }
        if let Some(agent) = &self.agent
            && let Err(error) = agent.save_session()
        {
            let error = agent.redact(&format!(
                "Autosave failed: {error}. Session kept in memory."
            ));
            self.state
                .notify(Feedback::result(Kind::Error, error.clone()));
            self.save_error = Some(error);
        }
    }

    /// Runs `/copy`, `/process` or another panel command; returns false for other text.
    fn run_immediate(&mut self, submitted: &str) -> bool {
        let text = submitted.trim();
        let (name, arguments) = text
            .split_once(char::is_whitespace)
            .map_or((text, ""), |(name, arguments)| (name, arguments.trim()));
        if name.eq_ignore_ascii_case("/process") {
            self.open_processes(arguments);
        } else if name.eq_ignore_ascii_case("/agents") {
            if arguments.is_empty() {
                self.open_agents();
            } else {
                self.warn("Usage: /agents");
            }
        } else if name.eq_ignore_ascii_case("/mode") {
            self.open_mode(arguments);
        } else if name.eq_ignore_ascii_case("/todo") {
            if arguments.is_empty() {
                self.open_todo();
            } else {
                self.warn("Usage: /todo");
            }
        } else {
            return self.copy_command(text);
        }
        true
    }
}

/// Commands that run at once, even while a turn is busy.
pub(super) fn immediate(name: &str) -> bool {
    ["/copy", "/process", "/agents", "/todo", "/mode"]
        .iter()
        .any(|command| name.eq_ignore_ascii_case(command))
}

/// Commands that open a menu over a running turn instead of waiting for it.
/// Commands that start work or replace the conversation still wait.
pub(super) fn menu(name: &str) -> bool {
    let name = commands::canonical(name);
    ["/settings", "/model", "/effort"]
        .iter()
        .any(|command| name.eq_ignore_ascii_case(command))
}
