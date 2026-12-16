mod activity;
mod agents;
mod arrival;
mod ask;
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
mod goals;
mod held;
mod information;
mod input;
mod inspection;
mod jobs;
mod key_settings;
mod keys;
mod line;
mod lsp;
mod markdown;
mod mcp;
mod motion;
mod permission;
mod persistence;
mod poll;
mod processes;
mod prose;
mod providers;
mod quit;
mod recovery;
mod references;
mod render;
mod resize;
mod routing;
mod selector;
mod settings;
mod startup;
mod state;
mod suggestions;
mod syntax;
#[cfg(test)]
mod temporary_tests;
mod terminal;
mod terminal_output;
#[cfg(test)]
pub(crate) mod test_screen;
mod text;
mod theme;
mod todo;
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
    started: Instant,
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
    provider_parent: Option<(bool, selector::ProviderGroup)>,
    /// What the terminal last reported, which only the Auto theme follows.
    light_terminal: bool,
    /// The open panel came from the commands sheet, so Esc goes back to it.
    from_commands: bool,
    auth_accounts: Vec<crate::auth::Account>,
    auth_provider: &'static str,
    auth_account_index: Option<usize>,
    auth_updates: Option<std::sync::mpsc::Receiver<crate::auth::SignInUpdate>>,
    auth_browser_url: Option<String>,
    auth_model_switch: bool,
    auth_signing_out: bool,
    pending_command: Option<usize>,
    /// The open command row's name, also while a turn keeps it off the conversation.
    local_command: Option<String>,
    exit_requested: bool,
    persistence: Option<crate::sessions::Handle>,
    saved_sessions: Vec<crate::sessions::Summary>,
    save_error: Option<String>,
    copy_targets: Vec<crate::copy::Target>,
    copy_job: Option<(String, crate::clipboard::Job)>,
    deletion_job: Option<delete::Job>,
    imports: Vec<attach::Import>,
    settings_parent: Option<selector::Setting>,
    mcp: mcp::Ui,
    lsp: lsp::Ui,
    /// Reads the current conversation's processes, including while a worker owns the agent.
    process_observer: crate::tools::processes::Observer,
    /// The completions this interface has shown.
    process_cursor: usize,
    process_update_due: Option<Instant>,
    /// A process that ends by itself may continue the conversation. False
    /// after a stopped or failed turn, until the user sends something.
    process_auto_resume: bool,
    collaboration_observer: crate::collaboration::Observer,
    question_observer: crate::ask::Observer,
    goal_observer: crate::goal::Observer,
    /// The conversation's permissions, shared with the agent and its collaborators.
    permission_observer: crate::permissions::Permissions,
    todo_message_len: usize,
    /// When the chat draft was last typed in, until it is sent.
    typed: Option<Instant>,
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
    fn new(mut agent: Agent, config: SessionConfig, terminal: Option<Terminal>) -> Self {
        let mcp_error = agent
            .configure_mcp(
                config
                    .store
                    .path()
                    .parent()
                    .expect("configuration directory"),
            )
            .err();
        let lsp_error = agent
            .configure_lsp(
                config
                    .store
                    .path()
                    .parent()
                    .expect("configuration directory"),
            )
            .err();
        let skills = agent.skills().map_or(0, |skills| skills.len());
        let agents = agent.archive().directory.join("AGENTS.md").is_file();
        let needs_model = !config.settings.has_model() || !agent.has_model();
        let state = State {
            width: terminal.as_ref().map_or(80, |terminal| terminal.size.0),
            height: terminal.as_ref().map_or(24, |terminal| terminal.size.1),
            effort: agent.effort().name().into(),
            queue: drafts::Queue::new(agent.inbox()),
            opening: state::Opening {
                skills,
                agents,
                needs_model,
                ..state::Opening::default()
            },
            ..State::default()
        };
        let persistence = agent.sessions();
        let mut app = Self {
            started: Instant::now(),
            archive: agent.archive(),
            process_observer: agent.processes(),
            process_cursor: 0,
            process_update_due: None,
            process_auto_resume: true,
            collaboration_observer: agent.collaboration(),
            question_observer: agent.questions(),
            goal_observer: agent.goals(),
            permission_observer: agent.permissions(),
            todo_message_len: usize::MAX,
            typed: None,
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
            provider_parent: None,
            light_terminal: false,
            from_commands: false,
            auth_accounts: vec![],
            auth_provider: "openai",
            auth_account_index: None,
            auth_updates: None,
            auth_browser_url: None,
            auth_model_switch: false,
            auth_signing_out: false,
            pending_command: None,
            local_command: None,
            exit_requested: false,
            persistence,
            saved_sessions: vec![],
            save_error: None,
            copy_targets: vec![],
            copy_job: None,
            deletion_job: None,
            imports: Vec::new(),
            settings_parent: None,
            mcp: mcp::Ui::default(),
            lsp: lsp::Ui::default(),
            #[cfg(test)]
            copied_text: None,
            #[cfg(test)]
            clipboard_image: None,
        };
        app.recent_sessions();
        app.watch_processes();
        app.refresh_agents();
        app.question_observer.set_available(true);
        app.goal_observer.set_available(true);
        app.refresh_goal();
        app.permission_observer
            .set_surface(crate::permissions::Surface::Panel);
        app.refresh_question();
        app.refresh_permission();
        app.refresh_todo();
        app.refresh_context();
        if let Some(error) = mcp_error {
            app.warn(&error);
        }
        if let Some(error) = lsp_error {
            app.warn(&error);
        }
        app
    }

    /// Reads the engine's projection while the application holds the agent;
    /// a running turn reports its own through events.
    fn refresh_context(&mut self) {
        if let Some(agent) = &self.agent {
            self.state.context = Some(agent.context_status());
            self.state.opening.needs_model =
                !self.config.settings.has_model() || !agent.has_model();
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

#[cfg(test)]
pub(crate) fn close_fixture(agent: Agent, config: SessionConfig) {
    drop(App::new(agent, config, None));
}

/// Opens the TUI; a non-empty `draft` starts the composer, as `--attach` does.
/// Run options apply to a conversation resumed at launch; a new conversation
/// already starts with them. `resume_goal` applies after restoring the session.
#[allow(clippy::too_many_arguments)]
pub(crate) fn launch(
    mut agent: Agent,
    config: SessionConfig,
    resume: Option<Option<String>>,
    draft: crate::attachments::Prompt,
    notice: Option<StartupNotice>,
    selection: crate::cli::Selection,
    resume_goal: bool,
) -> Result<(), String> {
    agent.enable_sessions(
        config
            .store
            .path()
            .parent()
            .expect("configuration directory"),
    )?;
    let terminal = Terminal::open()?;
    let mut app = App::new(agent, config, Some(terminal));
    app.apply_theme();
    let mut background = background::Probe::start()?;
    if !draft.is_empty() {
        app.state.editor.set(draft);
    }
    app.prepare_resume(resume, &selection)?;
    app.restore_staged();
    if resume_goal {
        // Re-arm the observer, not a second worker. Any restored Ask still
        // owns the turn until answered; the normal poll order starts the Goal.
        app.goal_observer.resume()?;
        app.goal_notice(Kind::Notice, "Goal resumed");
        app.refresh_goal();
    }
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
        app.terminal.as_mut().unwrap().check()?;
        dirty |= app.poll_with_goal(false)?;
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
        if let Some(decoded) = decoder.idle() {
            if app.input(decoded)? {
                return Ok(());
            }
            dirty = true;
        }
        // Consume complete geometry snapshots before painting. Bound this pass
        // so key bursts cannot starve worker events or the display.
        let events: Vec<_> = pending
            .take()
            .into_iter()
            .chain(app.terminal.as_ref().unwrap().input.try_iter().take(64))
            .collect();
        for event in events {
            // Worker events were polled above; a wake carries no input.
            if matches!(event, Input::Wake) {
                continue;
            }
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
        // An Escape prefix is also buffered input until the probe or decoder
        // settles it. Check the channel again after the bounded pass, too.
        if !background.holding_input() && decoder.wait().is_none() {
            dirty |= app.schedule_goal_after_input(&mut pending, |app| {
                app.terminal.as_ref().unwrap().input.try_recv().ok()
            });
        }
        if dirty {
            app.capture_input();
        }
        dirty |= app.persist_input(false);
        if dirty || app.renderer.needs_draw(&app.state, Instant::now()) {
            let model = app.archive.redactor.text(&app.archive.model);
            let directory = app
                .archive
                .redactor
                .text(&app.archive.directory.to_string_lossy());
            app.renderer.draw(&app.state, &model, &directory)?;
            drawn_clock = Some(motion::clock(&app.state));
            if let Some(event) = goals::confirmation_drawn(&mut app.state, || {
                pending
                    .take()
                    .or_else(|| app.terminal.as_ref().unwrap().input.try_recv().ok())
            }) {
                pending = Some(event);
                dirty = true;
                continue;
            }
            dirty = false;
        }
        if pending.is_some() {
            continue;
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
            let delay = app
                .process_update_due
                .map_or(delay, |due| delay.min(due.saturating_duration_since(now)));
            let delay = delay.min(background.wait().unwrap_or(Duration::MAX));
            let delay = delay.min(decoder.wait().unwrap_or(Duration::MAX));
            if app.copy_job.is_some() || !app.imports.is_empty() || app.references_pending() {
                delay.min(Duration::from_millis(20))
            } else if motion::loading(&app.state) || view::opening::animated(&app.state) {
                delay.min(motion::FRAME)
            } else if app.state.processes.is_some() {
                delay.min(processes::REFRESH)
            } else {
                delay
            }
        }) {
            Ok(event) => pending = Some(event),
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Terminal input closed. Use jecode --plain.".into());
            }
            Err(RecvTimeoutError::Timeout) => {
                // Animation draws once per motion frame or clock second.
                dirty |= (app.state.activity.is_some()
                    || motion::loading(&app.state)
                    || view::opening::animated(&app.state))
                    && drawn_clock != Some(motion::clock(&app.state));
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Waiting calls end unrun; resume records them as not run.
        self.goal_observer.set_available(false);
        self.permission_observer
            .set_surface(crate::permissions::Surface::None);
        if self
            .state
            .activity
            .as_ref()
            .is_some_and(|activity| activity.stopping)
        {
            self.question_observer.set_available(false);
        } else {
            self.question_observer.suspend();
        }
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
        // Finish process cleanup before returning control to the caller's shell.
        drop(self.copy_job.take());
        self.imports.clear();
        drop(self.worker.take());
        // The worker may have accepted input whose event was never polled.
        self.reconcile_accepted();
        drop(self.job.take());
        let deletion_error = self.finish_delete(true).err();
        let title_error = self
            .agent
            .as_mut()
            .and_then(|agent| agent.finish_session().err());
        self.persist_input(true);
        self.collect_attachments();
        let fullscreen = self.terminal.is_some();
        // The guardian leaves the alternate screen before any shell output.
        drop(self.terminal.take());
        if fullscreen {
            self.print_exit();
        }
        if let Some(error) = deletion_error {
            eprintln!("{}", self.archive.redactor.text(&error));
        }
        if let Some(error) = title_error {
            eprintln!("{}", self.archive.redactor.text(&error));
        }
        if let Some(error) = &self.save_error {
            eprintln!("{error}");
        }
    }
}

mod exit;

#[cfg(test)]
mod auto_compact_tests;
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
mod measurement_work_tests;
#[cfg(test)]
mod persistence_smoke;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod prompt_cache_tests;
#[cfg(test)]
mod recent_tests;
#[cfg(test)]
mod routing_tests;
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
mod startup_session_tests;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tool_details_tests;
