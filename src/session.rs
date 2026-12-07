mod agents;
mod ask;
mod attach;
pub mod commands;
mod copy;
pub(crate) mod delete;
mod goal;
mod lines;
mod lsp;
mod permission;
mod persistence;
mod processes;
mod settings;
pub(crate) mod temporary;
mod todo;
pub use settings::SessionConfig;

use crate::agent::Agent;
use crate::attachments::{Attachment, Prompt};
use crate::console::Console;
use crate::events::{Event, EventSink};
use lines::ChatInput;
#[cfg(test)]
use std::io::BufRead;
use std::{io::Write, task::Poll};

/// A line-based chat whose first message carries `staged` attachments.
#[cfg(test)]
pub fn chat(
    agent: &mut Agent,
    config: &mut SessionConfig,
    input: &mut impl BufRead,
    output: &mut impl Write,
    status: &mut impl Write,
    staged: Vec<Attachment>,
) -> Result<(), String> {
    chat_inner(
        agent,
        config,
        &mut lines::Blocking(input),
        output,
        status,
        staged,
        ChatStart::default(),
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn chat_with_resume(
    agent: &mut Agent,
    config: &mut SessionConfig,
    input: &mut impl BufRead,
    output: &mut impl Write,
    status: &mut impl Write,
    id: Option<String>,
    staged: Vec<Attachment>,
    selection: &crate::cli::Selection,
) -> Result<(), String> {
    chat_inner(
        agent,
        config,
        &mut lines::Blocking(input),
        output,
        status,
        staged,
        ChatStart {
            resume: Some(id),
            selection: selection.clone(),
            resume_goal: false,
        },
    )
}

#[derive(Default)]
pub(crate) struct ChatStart {
    pub resume: Option<Option<String>>,
    pub selection: crate::cli::Selection,
    pub resume_goal: bool,
}

/// The terminal frontend owns stdin. Setup has released its reader before here.
pub(crate) fn chat_terminal(
    agent: &mut Agent,
    config: &mut SessionConfig,
    output: &mut impl Write,
    status: &mut impl Write,
    staged: Vec<Attachment>,
    start: ChatStart,
) -> Result<(), String> {
    chat_inner(
        agent,
        config,
        &mut lines::Terminal::default(),
        output,
        status,
        staged,
        start,
    )
}

fn chat_inner(
    agent: &mut Agent,
    config: &mut SessionConfig,
    input: &mut impl ChatInput,
    output: &mut impl Write,
    status: &mut impl Write,
    mut staged: Vec<Attachment>,
    start: ChatStart,
) -> Result<(), String> {
    agent.set_process_resume_on_input();
    let previous = agent.sessions();
    agent.enable_sessions(
        config
            .store
            .path()
            .parent()
            .expect("configuration directory"),
    )?;
    writeln!(output, "Jecode - {}\nWorking directory: {}\nTools execute directly. Type a task, /help for commands, or /exit to quit.", agent.model(), std::env::current_dir().map_err(|error| error.to_string())?.display())
        .map_err(|error| error.to_string())?;
    let mut process_resume = true;
    if let Some(id) = start.resume {
        persistence::resume_with_selection(
            agent,
            config,
            id.as_deref(),
            Some(&start.selection),
            input,
            output,
            status,
        )?;
        if start.resume_goal {
            goal::command(agent, "resume", input, output)?;
        }
        if agent.has_pending_question() {
            process_resume = resume_question(agent, input, output, status)?;
        }
        if agent.has_open_collaboration_report() {
            run_plain(agent, Work::Collaboration, input, output, status)?;
        }
    } else {
        persistence::hint(agent, output)?;
        if agent.can_continue_goal() {
            writeln!(output, "Goal started.").map_err(|error| error.to_string())?;
        }
    }
    attach::transfer(agent, previous.as_ref(), &mut staged)?;
    if !staged.is_empty() {
        attach::announce(&staged, output)?;
    }
    loop {
        if agent.has_pending_question() {
            process_resume = resume_question(agent, input, output, status)?;
        }
        if agent.has_open_collaboration_report() {
            run_plain(agent, Work::Collaboration, input, output, status)?;
        }
        // Reading the next line blocks, so a process that ends while it waits
        // continues here, after that line or an empty one.
        // A failed continuation is reported and waits for the next message.
        if process_resume && !agent.can_continue_goal() && agent.can_continue_processes() {
            let result = run_plain(agent, Work::Processes, input, output, status)
                .and_then(|()| agent.save_session());
            if let Err(error) = result {
                process_resume = false;
                writeln!(status, "{}", agent.redact(&error)).map_err(|error| error.to_string())?;
            }
        }
        let next = if agent.can_continue_goal() {
            // A submitted message or stop takes priority over another Goal
            // turn. No line ready is not a request to wait for input.
            match input.ready_line()? {
                Poll::Ready(line) => line,
                Poll::Pending => {
                    let result = run_plain(agent, Work::Goal, input, output, status)
                        .and_then(|()| agent.save_session());
                    if let Err(error) = result {
                        process_resume = false;
                        writeln!(status, "{}", agent.redact(&error))
                            .map_err(|error| error.to_string())?;
                        agent.goals().pause("Turn failed")?;
                    }
                    continue;
                }
            }
        } else {
            write!(output, "\n> ")
                .and_then(|_| output.flush())
                .map_err(|error| error.to_string())?;
            input.next_line()?
        };
        let Some(raw_line) = next else {
            return agent.finish_session();
        };
        let line = raw_line.trim();
        if line.is_empty() && staged.is_empty() {
            continue;
        }
        let (name, arguments) = commands::split(line).unwrap_or(("", ""));
        let name = commands::canonical(name).to_ascii_lowercase();
        let runs_agent = !line.starts_with('/') || name == "/init" && arguments.is_empty();
        if runs_agent {
            process_resume = true;
        }
        let direct_write = name == "/process"
            && arguments
                .split_whitespace()
                .next()
                .is_some_and(|action| action.eq_ignore_ascii_case("write"));
        let process_arguments = if direct_write {
            raw_line
                .trim_end_matches(['\r', '\n'])
                .trim_start()
                .split_once(char::is_whitespace)
                .map_or(arguments, |(_, rest)| rest.trim_start())
        } else {
            arguments
        };
        let result = match (name.as_str(), arguments) {
            ("/exit", "") => return agent.finish_session(),
            ("/help", "") => {
                agent.record_local_details(
                    "/help",
                    "Commands and controls",
                    "notice",
                    &commands::COMMANDS
                        .iter()
                        .filter(|command| command.plain_usage.is_some())
                        .map(|command| (command.name.into(), command.description(false).into()))
                        .collect::<Vec<_>>(),
                );
                writeln!(output, "{}", commands::help(false)).map_err(|error| error.to_string())
            }
            ("/skills", "") => agent.skills().and_then(|skills| {
                let (result, details) = commands::skills_catalog(
                    skills
                        .into_iter()
                        .map(|skill| (skill.name, skill.description)),
                    agent.skill_warnings(),
                );
                agent.record_local_details("/skills", &result, "notice", &details);
                writeln!(output, "{}", agent.redact(&result)).map_err(|error| error.to_string())?;
                for (name, description) in details {
                    writeln!(
                        output,
                        "{}  {}",
                        agent.redact(&name),
                        agent.redact(&description)
                    )
                    .map_err(|error| error.to_string())?;
                }
                Ok(())
            }),
            ("/copy", "") => copy::print(agent, input, output),
            ("/resume", "") => {
                let previous = agent.sessions();
                persistence::resume(agent, config, None, input, output, status)
                    .and_then(|()| attach::transfer(agent, previous.as_ref(), &mut staged))
            }
            ("/process", _) => processes::print(agent, process_arguments, output),
            ("/agents", _) => agents::print(agent, arguments, output),
            ("/todo", "") => todo::print(agent, output),
            ("/goal", _) => {
                if matches!(crate::goal::command(arguments), crate::goal::Command::Pause)
                    && agent.can_continue_goal()
                {
                    process_resume = false;
                }
                goal::command(agent, arguments, input, output)
            }
            ("/tmp", _) => temporary::print(agent, arguments, output),
            ("/resume", _) => {
                let previous = agent.sessions();
                persistence::resume(agent, config, Some(arguments), input, output, status)
                    .and_then(|()| attach::transfer(agent, previous.as_ref(), &mut staged))
            }
            ("/export", "") => agent.archive().save().and_then(|path| {
                agent.record_local(
                    "/export",
                    &format!("Exported conversation to {}", path.display()),
                );
                writeln!(output, "Exported conversation to {}", path.display())
                    .map_err(|error| error.to_string())
            }),
            ("/new", "") => {
                agent.start_new_selection(
                    &config.settings.backend_id,
                    config.settings.model.clone(),
                    config.settings.effort,
                )?;
                agent.record_local("/new", "New conversation · saved defaults applied");
                writeln!(output, "Conversation cleared.").map_err(|error| error.to_string())
            }
            ("/mcp", "") => {
                let home = config
                    .store
                    .path()
                    .parent()
                    .ok_or("Missing configuration directory")?;
                let (summary, text) = mcp_overview(home);
                agent.record_local("/mcp", &summary);
                writeln!(output, "{}", agent.redactor().text(&text))
                    .map_err(|error| error.to_string())
            }
            ("/lsp", "") => {
                let home = config
                    .store
                    .path()
                    .parent()
                    .ok_or("Missing configuration directory")?;
                lsp::print(agent, home, output)
            }
            ("/settings", "") => config.configure(agent, input, output).map(|()| {
                agent.record_local(line, "Settings closed · current conversation kept");
            }),
            ("/routing", "") => config.change_routing(agent, input, output),
            ("/permissions", _) => permission::command(agent, arguments, output),
            ("/effort", "") => config.change_effort(agent, None, input, output),
            ("/effort", _) => config.change_effort(agent, Some(arguments), input, output),
            ("/model", "") => config.change_model(agent, None, input, output),
            ("/model", _) => config.change_model(agent, Some(arguments), input, output),
            ("/init", "") => {
                let prompt = Prompt::plain(commands::INIT_PROMPT);
                run_plain(agent, Work::Turn(prompt), input, output, status)
            }
            (name, _) if name.starts_with('/') => {
                agent.record_local_details(line, &commands::unknown(line), "error", &[]);
                writeln!(output, "Unknown command. Use /help to see commands.")
                    .map_err(|error| error.to_string())
            }
            _ => {
                let prompt = Prompt::new(line.to_owned(), staged.clone());
                let before = agent.archive().messages.lock().unwrap().len();
                let result = run_plain(agent, Work::Turn(prompt.clone()), input, output, status);
                let accepted =
                    agent.archive().messages.lock().unwrap().get(before) == Some(&prompt.message());
                if accepted {
                    staged.clear();
                    result.and(attach::save(agent, &staged))
                } else {
                    result
                }
            }
        };
        let result = result.and(agent.save_session());
        if let Err(error) = result {
            if runs_agent {
                process_resume = false;
                agent.goals().pause("Turn failed")?;
            }
            if line.starts_with('/') {
                if direct_write {
                    agent.record_local_details(
                        "/process write [direct input]",
                        "Direct terminal input failed",
                        "error",
                        &[],
                    );
                } else if name == "/goal" {
                    agent.record_local_details("/goal", &error, "error", &[]);
                } else {
                    agent.record_local_details(line, &error, "error", &[]);
                }
            }
            writeln!(status, "{}", agent.redact(&error)).map_err(|error| error.to_string())?;
        }
    }
}

/// A failed answer or continuation is reported and the chat stays open.
fn resume_question(
    agent: &mut Agent,
    input: &mut impl ChatInput,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<bool, String> {
    let result =
        run_plain(agent, Work::Question, input, output, status).and_then(|()| agent.save_session());
    match result {
        Ok(()) => Ok(true),
        Err(error) => {
            writeln!(status, "{}", agent.redact(&error)).map_err(|error| error.to_string())?;
            Ok(false)
        }
    }
}

enum Work {
    Turn(Prompt),
    Goal,
    Question,
    Collaboration,
    Processes,
}

fn run_plain(
    agent: &mut Agent,
    work: Work,
    input: &mut impl ChatInput,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<(), String> {
    let questions = agent.questions();
    let permissions = agent.permissions();
    let goals = agent.goals();
    let active_goal = || {
        goals
            .current()
            .is_some_and(|goal| goal.status == crate::goal::Status::Active)
    };
    if matches!(work, Work::Turn(_) | Work::Goal) && active_goal() {
        input.prefetch()?;
    }
    let session = agent.sessions();
    let redactor = agent.redactor();
    questions.set_available(true);
    goals.set_available(true);
    permissions.set_surface(crate::permissions::Surface::Inline);
    let mut console = Console::new(output, status);
    let mut sink = |event: Event| -> Result<(), String> {
        if let Event::UserQuestion { request } = &event {
            input.keep_ready_line()?;
            return ask::answer(
                &questions,
                request,
                session.as_ref().ok_or("Question session is unavailable")?,
                input,
                console.output(),
            );
        }
        if let Event::PermissionRequest { request, waiting } = &event {
            input.keep_ready_line()?;
            return permission::decide(
                &permissions,
                &redactor,
                request,
                *waiting,
                input,
                console.output(),
            );
        }
        if let Event::GoalProposal { proposal } = &event {
            input.keep_ready_line()?;
            return goal::answer(&goals, proposal, &redactor, input, console.output());
        }
        if matches!(&event, Event::ToolFinished { name, .. } if name == "goal") && active_goal() {
            input.prefetch()?;
        }
        console.emit(event)
    };
    let result = match work {
        Work::Turn(prompt) => agent.run_turn(prompt, &mut sink),
        Work::Goal => agent.continue_goal(&mut sink).map(|_| ()),
        Work::Question => agent.continue_question(&mut sink).map(|_| ()),
        Work::Collaboration => agent.continue_collaboration(&mut sink).map(|_| ()),
        Work::Processes => agent.continue_processes(&mut sink).map(|_| ()),
    };
    questions.set_available(false);
    goals.set_available(false);
    permissions.set_surface(crate::permissions::Surface::None);
    result
}

/// The plain `/mcp` listing: a recorded summary and the user's own view.
fn mcp_overview(home: &std::path::Path) -> (String, String) {
    crate::manage::mcp::overview(home)
}

#[cfg(test)]
mod ask_tests;
#[cfg(test)]
mod goal_tests;
#[cfg(test)]
mod permission_tests;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod temporary_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod work_tests;
