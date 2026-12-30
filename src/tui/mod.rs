mod activity;
mod agents;
mod attach;
mod background;
mod cards;
mod commands;
#[cfg(test)]
mod completion_tests;
mod conversations;
mod copy;
mod delete;
mod display;
mod drafts;
mod editor;
mod feedback;
mod held;
mod input;
mod jobs;
mod keys;
mod line;
mod markdown;
mod modes;
mod motion;
mod persistence;
mod poll;
mod processes;
mod prose;
mod providers;
mod recovery;
mod render;
mod selector;
mod settings;
mod state;
mod syntax;
#[cfg(test)]
mod temporary_tests;
mod terminal;
#[cfg(test)]
pub(crate) mod test_screen;
mod text;
mod theme;
mod transcript;
mod view;
mod viewport;
mod worker;

use crate::{agent::Agent, backend::Model, export::Archive, session::SessionConfig};
use feedback::Feedback;
use jobs::Job;
use keys::{Decoded, Decoder};
use state::{Kind, State};
use std::collections::HashSet;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use std::time::Instant;
use terminal::{Input, Terminal};
use worker::Worker;

pub(crate) struct StartupNotice {
    pub text: String,
    pub action: (&'static str, &'static str),
}

struct App {
    agent: Option<Agent>,
    worker: Option<Worker>,
    submission: Option<recovery::Submission>,
    archive: Archive,
    config: SessionConfig,
    terminal: Option<Terminal>,
    state: State,
    renderer: display::Display,
    job: Option<Job>,
    catalog: Vec<Model>,
    catalog_services: Option<crate::backend::Services>,
    /// What the terminal last reported, which only the Auto theme follows.
    light_terminal: bool,
    /// The open panel came from the commands sheet, so Esc goes back to it.
    from_commands: bool,
    command_filter: Option<(editor::Editor, usize)>,
    pending_command: Option<String>,
    exit_requested: bool,
    persistence: Option<crate::sessions::Handle>,
    input_dirty: bool,
    saved_sessions: Vec<crate::sessions::Summary>,
    save_error: Option<String>,
    copy_targets: Vec<crate::copy::Target>,
    copy_job: Option<(String, crate::clipboard::Job)>,
    deletion_job: Option<delete::Job>,
    imports: Vec<attach::Import>,
    /// Reads the current conversation's processes, including while a worker owns the agent.
    process_observer: crate::tools::processes::Observer,
    /// The completions this interface has shown.
    process_cursor: usize,
    /// A process that ends by itself may continue the conversation. False
    /// after a stopped or failed turn, until the user sends something.
    process_auto_resume: bool,
    collaboration_observer: crate::collaboration::Observer,
    /// The conversation's mode, shared with the agent and its collaborators.
    modes: crate::sessions::Modes,
    collaboration_cursor: usize,
    /// The record revisions `state.collaboration` shows.
    collaboration_records: Vec<crate::collaboration::Seen>,
    collaboration_seen: HashSet<usize>,
    /// Running agent calls whose events replace their rows.
    collaboration_receipt_calls: HashSet<String>,
    collaboration_return_pending: bool,
    collaboration_auto_resume: bool,
    /// What menus read while a turn holds the agent.
    held: Option<held::Facts>,
    /// Choices made during the turn, applied when it returns the agent.
    deferred: Vec<held::Deferred>,
    #[cfg(test)]
    copied_text: Option<String>,
    #[cfg(test)]
    clipboard_image: Option<Result<Vec<u8>, String>>,
}

impl App {
    fn new(agent: Agent, config: SessionConfig, terminal: Option<Terminal>) -> Self {
        let state = State {
            width: terminal.as_ref().map_or(80, |terminal| terminal.size.0),
            height: terminal.as_ref().map_or(24, |terminal| terminal.size.1),
            effort: agent.effort().name().into(),
            queue: drafts::Queue::new(agent.inbox()),
            ..State::default()
        };
        let persistence = agent.sessions();
        let mut app = Self {
            archive: agent.archive(),
            process_observer: agent.processes(),
            process_cursor: 0,
            process_auto_resume: true,
            collaboration_observer: agent.collaboration(),
            modes: agent.modes(),
            collaboration_cursor: 0,
            collaboration_records: Vec::new(),
            collaboration_seen: HashSet::new(),
            collaboration_receipt_calls: HashSet::new(),
            collaboration_return_pending: false,
            collaboration_auto_resume: true,
            held: None,
            deferred: Vec::new(),
            agent: Some(agent),
            worker: None,
            submission: None,
            config,
            renderer: display::Display::new((state.width, state.height)),
            terminal,
            state,
            job: None,
            catalog: vec![],
            catalog_services: None,
            light_terminal: false,
            from_commands: false,
            command_filter: None,
            pending_command: None,
            exit_requested: false,
            persistence,
            input_dirty: true,
            saved_sessions: vec![],
            save_error: None,
            copy_targets: vec![],
            copy_job: None,
            deletion_job: None,
            imports: Vec::new(),
            #[cfg(test)]
            copied_text: None,
            #[cfg(test)]
            clipboard_image: None,
        };
        app.watch_processes();
        app.watch_autosave();
        app.watch_collaboration();
        app.refresh_agents();
        app.refresh_mode();
        app.refresh_context();
        app
    }

    /// Reads the engine's projection while the application holds the agent;
    /// a running turn reports its own through events.
    fn refresh_context(&mut self) {
        if let Some(agent) = &self.agent {
            self.state.context = Some(agent.context_status());
        }
    }

    /// Runs a turn whose events wake the loop as soon as they are queued.
    fn run_worker(&mut self, worker: Worker) {
        if let Some(terminal) = &self.terminal {
            worker.events.wake_with(terminal.waker());
        }
        self.worker = Some(worker);
    }

    /// A turn or deletion is running; new prompts wait in the queue.
    fn busy(&self) -> bool {
        self.worker.is_some() || self.deletion_job.is_some()
    }

    /// Nothing runs in the background, including other jobs.
    fn idle(&self) -> bool {
        !self.busy() && self.job.is_none()
    }
}

fn terminal_error(error: String) -> String {
    format!("{error}\nFor a single task, run `jecode \"PROMPT\"` or pipe input to jecode.")
}

/// Opens the TUI; a non-empty `draft` starts the composer, as `--attach` does.
/// Run options apply to a conversation resumed at launch; a new conversation
/// already starts with them.
pub(crate) fn launch(
    mut agent: Agent,
    config: SessionConfig,
    resume: Option<Option<String>>,
    draft: crate::attachments::Prompt,
    notice: Option<StartupNotice>,
    selection: crate::cli::Selection,
) -> Result<(), String> {
    if resume.is_none() && selection.provider.is_none() && !config.settings.has_model() {
        return Err(
            "Jecode is not configured. Run `jecode setup` in a terminal, then start jecode again."
                .into(),
        );
    }
    agent.enable_sessions(
        config
            .store
            .path()
            .parent()
            .expect("configuration directory"),
    )?;
    let terminal = Terminal::open().map_err(terminal_error)?;
    let mut app = App::new(agent, config, Some(terminal));
    app.apply_theme();
    let mut background = background::Probe::start()?;
    if !draft.is_empty() {
        app.state.editor.set(draft);
    }
    app.prepare_resume(resume, &selection)?;
    app.restore_staged();
    if let Some(notice) = notice {
        let mut feedback = Feedback::result(Kind::Warning, app.archive.redactor.text(&notice.text));
        feedback.action = Some(notice.action);
        app.state.notify(feedback);
    }
    let mut decoder = Decoder::default();
    let mut dirty = true;
    let mut pending = None;
    let mut drawn_clock = None;
    loop {
        let terminal = app.terminal.as_mut().unwrap();
        terminal.check().map_err(terminal_error)?;
        // Collect a bounded burst. Clear coalesced wakes before polling their
        // owners, so anything arriving after its poll can wake the next pass.
        let events: Vec<_> = pending
            .take()
            .into_iter()
            .chain(terminal.input.try_iter().take(64))
            .filter(|event| {
                if matches!(event, Input::Wake) {
                    terminal.acknowledge_wake();
                    false
                } else {
                    true
                }
            })
            .collect();
        dirty |= app.poll()?;
        if app.exit_requested {
            return Ok(());
        }
        let (replayed, fallback) = background.expire();
        if let Some(light) = fallback {
            app.terminal_background(light);
            dirty = true;
        }
        for event in replayed {
            if app.terminal_event(event, &mut decoder)? {
                return Ok(());
            }
            dirty = true;
        }
        // Resolve an expired Escape before later queued keys, even if worker
        // or resize events kept the input queue busy.
        while let Some(decoded) = decoder.idle() {
            if app.input(decoded)? {
                return Ok(());
            }
            dirty = true;
        }
        for event in events {
            let (forwarded, light) = background.feed(event);
            if let Some(light) = light {
                app.terminal_background(light);
            }
            for event in forwarded {
                if app.terminal_event(event, &mut decoder)? {
                    return Ok(());
                }
            }
            dirty = true;
        }
        if app.input_dirty {
            app.capture_input();
            app.input_dirty = false;
        }
        dirty |= app.persist_input(false);
        dirty |= app.state.advance_write_hint(motion::frame());
        if dirty || app.renderer.needs_draw(&app.state, Instant::now()) {
            let model = app.archive.redactor.text(&app.archive.model);
            let directory = app
                .archive
                .redactor
                .text(&app.archive.directory.to_string_lossy());
            app.renderer.draw(&app.state, &model, &directory)?;
            if app.renderer.reading()
                && !app.state.queue.is_empty()
                && !view::panel_open(&app.state)
            {
                app.state.discard_brief();
            }
            drawn_clock = Some(motion::clock(&app.state));
            dirty = false;
        }
        match app.terminal.as_ref().unwrap().input.recv_timeout({
            let now = Instant::now();
            let delay = app
                .state
                .feedback_wait(now, app.renderer.wait(&app.state, now));
            // Worker events wake the loop; only a finishing turn is polled.
            let delay = if app
                .worker
                .as_ref()
                .is_some_and(|worker| worker.events.closed())
            {
                delay.min(Duration::from_millis(1))
            } else {
                delay
            };
            let autosave_due = if app.deletion_job.is_none() {
                app.persistence
                    .as_ref()
                    .and_then(|handle| handle.autosave_deadline(now))
            } else {
                None
            };
            let delay = autosave_due
                .map(|due| due.saturating_duration_since(now))
                .map_or(delay, |wait| delay.min(wait));
            let delay = delay.min(background.wait().unwrap_or(Duration::MAX));
            let delay = delay.min(decoder.wait().unwrap_or(Duration::MAX));
            // Input (such as Esc out of a panel) can unblock work after the poll above.
            if app.queue_ready() || app.collaboration_ready() || app.process_ready() {
                Duration::ZERO
            } else if app.job.is_some()
                || app.deletion_job.is_some()
                || app.copy_job.is_some()
                || !app.imports.is_empty()
            {
                delay.min(Duration::from_millis(20))
            } else if app.state.activity.is_some()
                || motion::loading(&app.state)
                || app.state.write_hint.moving()
            {
                delay.min(motion::FRAME)
            } else {
                delay
            }
        }) {
            Ok(event) => pending = Some(event),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(terminal_error("Terminal input closed".into()));
            }
            Err(RecvTimeoutError::Timeout) => {
                // Animation draws once per motion frame or clock second.
                dirty |= (app.state.activity.is_some() || motion::loading(&app.state))
                    && drawn_clock != Some(motion::clock(&app.state));
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
        // Finish process cleanup before returning control to the caller's shell.
        drop(self.copy_job.take());
        self.imports.clear();
        let worker_error = if let Some(worker) = self.worker.take() {
            worker.cancel();
            match worker.finish() {
                Ok((agent, _)) => {
                    self.agent = Some(agent);
                    None
                }
                Err(error) => Some(error),
            }
        } else {
            None
        };
        // The worker may have accepted input whose event was never polled.
        self.reconcile_accepted();
        drop(self.job.take());
        let deletion_error = self.finish_delete(true).err();
        let checkpoint_error = self
            .agent
            .as_ref()
            .and_then(|agent| agent.save_session().err());
        self.persist_input(true);
        self.collect_attachments();
        let fullscreen = self.terminal.is_some();
        // The guardian leaves the alternate screen before any shell output.
        drop(self.terminal.take());
        if fullscreen {
            let error = deletion_error
                .or(checkpoint_error)
                .or(worker_error)
                .or_else(|| self.save_error.take());
            self.print_exit(error.as_deref());
        }
    }
}

mod exit;

#[cfg(test)]
mod conversation_tests;
#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod delete_tests;
#[cfg(test)]
mod feedback_tests;
#[cfg(test)]
mod held_projection_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod intraturn_tests;
#[cfg(test)]
mod long_work_smoke;
#[cfg(test)]
mod manual_tests;
#[cfg(test)]
mod measurement_tests;
#[cfg(test)]
mod persistence_smoke;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod recent_tests;
#[cfg(test)]
mod session_menu_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod shortcut_tests;
#[cfg(test)]
mod spacing_tests;
#[cfg(test)]
mod specimen;
#[cfg(test)]
mod tests;
