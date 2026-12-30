use super::{
    App, Feedback, Kind, Worker, activity::Activity, jobs::CatalogPurpose, selector::Selector,
};
use crate::{
    attachments::Prompt,
    effort::Effort,
    session::commands::{self, COMMANDS},
};

impl App {
    pub(super) fn submit(&mut self) -> Result<bool, String> {
        if !self.imports.is_empty() {
            self.warn("Attachments are still importing. Wait before sending your draft.");
            return Ok(false);
        }
        let mut prompt = self.state.editor.prompt();
        // Editing can expose a slash before a folded marker. Never interpret
        // invisible text as local command arguments, even in the busy path.
        if self.state.editor.folded()
            && prompt.text.trim_start().starts_with('/')
            && !prompt.text.trim().contains('\n')
        {
            self.warn("Remove the folded paste before running a command");
            return Ok(false);
        }
        if prompt.is_empty() {
            return Ok(false);
        }
        self.state.sent();
        self.input_dirty = true;
        let turn = self.held.is_some();
        if self.state.suggestions.visible
            && prompt.attachments.is_empty()
            && let Some(chosen) = self.state.suggestions.chosen()
        {
            prompt = Prompt::plain(chosen);
        }
        let command = command_parts(&prompt.text, prompt.attachments.is_empty());
        if let Some((name, _)) = command
            && !commands::COMMANDS
                .iter()
                .any(|command| command.name.eq_ignore_ascii_case(commands::canonical(name)))
        {
            // Reject before transferring the editor or queueing anything. Leave
            // completion so the error can be read beside the unchanged draft.
            self.state.suggestions.dismiss();
            self.state.notify(Feedback::result(
                Kind::Error,
                self.archive.redactor.text(&commands::unknown(name)),
            ));
            return Ok(false);
        }
        let runs_now = command.is_some_and(|(name, _)| immediate(name) || turn && menu(name));
        // A prefix like `/c` can also submit a different completion (`/copy`).
        let saved = if is_new(&prompt.text) {
            self.saved_draft_before_new()
        } else {
            None
        };
        let outgoing = if self.busy() && !runs_now {
            if let Err(error) = self.state.queue.push_draft(prompt, &mut self.state.editor) {
                self.warn(&error);
                return Ok(false);
            }
            None
        } else {
            Some((prompt, super::drafts::take_folded(&mut self.state.editor)))
        };
        if let Some(saved) = saved {
            self.state.editor.set(saved.prompt());
            self.state.editor.cursor = saved.cursor;
        }
        self.edited();
        // Saving the input records queued messages so the agent can accept them.
        self.capture_input();
        match outgoing {
            Some((prompt, folded)) => self.dispatch_draft(prompt, folded),
            None => Ok(false),
        }
    }

    pub(super) fn dispatch(&mut self, prompt: Prompt) -> Result<bool, String> {
        self.dispatch_draft(prompt, None)
    }

    pub(super) fn dispatch_draft(
        &mut self,
        prompt: Prompt,
        folded: Option<super::editor::Editor>,
    ) -> Result<bool, String> {
        let command = command_parts(&prompt.text, prompt.attachments.is_empty());
        if command.is_some() && self.run_immediate(&prompt.text) {
            return Ok(false);
        }
        self.capture_input();
        // Automatic dispatch keeps unread errors; only a submission clears them.
        self.state.clear_notice();
        let Some((name, arguments)) = command else {
            let input = self.agent.as_ref().unwrap().input_checkpoint();
            if let Err(error) = self.agent.as_mut().unwrap().prepare_turn(&prompt) {
                self.state.message(Kind::Error, &error);
                self.restore_failed_start(prompt, folded);
                return Ok(false);
            }
            self.state.history.record(&prompt);
            self.capture_input();
            self.refresh_context();
            self.state.begin_tool_turn();
            self.renderer.scroll(super::viewport::Scroll::End);
            let mut submission = super::recovery::Submission::new(input);
            submission.folded = folded;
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
        };
        let value = prompt.text.trim();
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
                ),
                Err(error) => self.local_finish(Kind::Error, &error),
            },
            "/model" => {
                if !arguments.is_empty()
                    && let Err(error) = crate::config::validate_model(arguments)
                {
                    self.local_finish(Kind::Error, &error);
                    return Ok(false);
                }
                if arguments.is_empty() {
                    self.open_model_providers();
                } else {
                    self.load_catalog(CatalogPurpose::Models {
                        id: Some(arguments.into()),
                    });
                }
            }
            "/effort" if !self.facts().has_model => self.local_finish(
                Kind::Warning,
                "No model · Choose a model with /model before setting effort",
            ),
            "/effort" => match if arguments.is_empty() {
                Ok(None)
            } else {
                Effort::parse(arguments).map(Some)
            } {
                Ok(Some(Effort::Default)) => {
                    let model = self.facts().model.clone();
                    self.apply_selection(model, Effort::Default)
                }
                Ok(Some(effort)) if !self.facts().services.validates_effort() => {
                    let model = self.facts().model.clone();
                    self.apply_selection(model, effort)
                }
                Ok(effort) => {
                    let model = self.facts().model.clone();
                    self.load_catalog(CatalogPurpose::Effort { model, effort })
                }
                Err(error) => self.local_finish(Kind::Error, &error),
            },
            _ => self.local_finish(Kind::Error, &commands::unknown(&name)),
        }
        Ok(false)
    }

    /// Starts tracking a local command so its outcome is recorded in the
    /// session. A menu used during a turn reports through notices instead.
    pub(super) fn local_start(&mut self, command: &str) {
        if self.held.is_some() {
            return;
        }
        self.state.separate_trace();
        self.pending_command = Some(command.into());
    }

    pub(super) fn local_finish(&mut self, kind: Kind, result: &str) {
        self.local_finish_with_change(kind, result, false);
    }

    pub(super) fn local_finish_change(&mut self, kind: Kind, result: &str) {
        self.local_finish_with_change(kind, result, true);
    }

    fn local_finish_with_change(&mut self, kind: Kind, result: &str, change: bool) {
        let result = self.archive.redactor.text(result);
        let mut feedback = Feedback::result(kind, result.clone());
        if change {
            feedback = feedback.change();
        }
        self.state.notify(feedback);
        self.local_finish_quiet(kind, &result);
    }

    pub(super) fn local_finish_quiet(&mut self, kind: Kind, result: &str) {
        let result = self.archive.redactor.text(result);
        if let Some(command) = self.pending_command.take()
            && let Some(agent) = &self.agent
        {
            agent.record_local_details(
                &command,
                &result,
                match kind {
                    Kind::Error => "error",
                    Kind::Warning => "warning",
                    _ => "notice",
                },
                &[],
            );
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

    /// Runs `/copy` or `/mode`; returns false for other text.
    fn run_immediate(&mut self, submitted: &str) -> bool {
        let text = submitted.trim();
        let (name, arguments) = text
            .split_once(char::is_whitespace)
            .map_or((text, ""), |(name, arguments)| (name, arguments.trim()));
        if name.eq_ignore_ascii_case("/mode") {
            self.open_mode(arguments);
        } else {
            return self.copy_command(text);
        }
        true
    }
}

fn command_parts(text: &str, no_attachments: bool) -> Option<(&str, &str)> {
    if no_attachments && !text.trim().contains('\n') {
        commands::split(text)
    } else {
        None
    }
}

fn is_new(text: &str) -> bool {
    command_parts(text, true).is_some_and(|(name, arguments)| {
        commands::canonical(name).eq_ignore_ascii_case("/new") && arguments.is_empty()
    })
}

fn new_prefix(text: &str) -> bool {
    text.starts_with('/')
        && ["/new", "/clear"].iter().any(|command| {
            command
                .get(..text.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(text))
        })
}

impl App {
    /// Typing `/new` over a saved draft must not replace it with the command.
    pub(super) fn saved_draft_before_new(&self) -> Option<crate::sessions::Draft> {
        let editor = &self.state.editor;
        let suggestions = &self.state.suggestions;
        let command = if suggestions.visible {
            suggestions.chosen().unwrap_or(&editor.text)
        } else {
            &editor.text
        };
        if editor.folded()
            || !editor.attachments.is_empty()
            || !(is_new(command) || new_prefix(editor.text.trim()))
        {
            return None;
        }
        let saved = self.persistence.as_ref()?.input_snapshot().draft;
        if saved.attachments.is_empty() {
            let text = saved.text.trim();
            // Do not carry the same command or one of its earlier prefixes.
            if text.is_empty() || text.eq_ignore_ascii_case(editor.text.trim()) || new_prefix(text)
            {
                return None;
            }
        }
        Some(saved)
    }
}

/// Commands that run at once, even while a turn is busy.
pub(super) fn immediate(name: &str) -> bool {
    ["/copy", "/mode"]
        .iter()
        .any(|command| name.eq_ignore_ascii_case(command))
}

/// Commands that open a menu over a running turn instead of waiting for it.
/// Commands that start work or replace the conversation still wait.
pub(super) fn menu(name: &str) -> bool {
    let name = commands::canonical(name);
    ["/model", "/effort"]
        .iter()
        .any(|command| name.eq_ignore_ascii_case(command))
}

/// Whether a command has to wait: what `submit` would queue, here never queued.
fn waits(name: &str, busy: bool, turn: bool) -> bool {
    busy && !immediate(name) && !(turn && menu(name))
}

impl App {
    pub(super) fn open_commands(&mut self) {
        self.state.clear_notice();
        let (busy, turn) = (self.busy(), self.held.is_some());
        self.state.selector = Some(Selector::commands(|name| waits(name, busy, turn)));
    }

    pub(super) fn run_command(&mut self, index: usize) -> Result<bool, String> {
        self.command_filter = self
            .state
            .selector
            .take()
            .map(|menu| (menu.editor, menu.selected));
        self.from_commands = true;
        self.state.sent();
        self.dispatch(Prompt::plain(COMMANDS[index].name))
    }

    /// Keeps the rows honest as work starts and ends under an open sheet.
    pub(super) fn sync_commands(&mut self) -> bool {
        let (busy, turn) = (self.busy(), self.held.is_some());
        self.state
            .selector
            .as_mut()
            .is_some_and(|menu| menu.hold_commands(|name| waits(name, busy, turn)))
    }

    /// Esc out of what the sheet opened goes back to it, one level at a time. Any other
    /// way out ends in the composer.
    pub(super) fn follow_commands(&mut self, escaped: bool) {
        if !self.from_commands || self.state.has_panel() {
            return;
        }
        self.from_commands = false;
        let previous = self.command_filter.take();
        if escaped {
            self.open_commands();
            if let (Some((filter, selected)), Some(menu)) = (previous, self.state.selector.as_mut())
            {
                menu.editor = filter;
                menu.refresh();
                if menu.selectable(selected) {
                    menu.selected = selected;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "commands/palette_tests.rs"]
mod palette_tests;
