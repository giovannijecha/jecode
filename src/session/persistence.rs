use super::{SessionConfig, delete};
use crate::{agent::Agent, input::read_line, sessions::Record};
use std::io::{BufRead, Write};

pub(super) fn hint(agent: &Agent, output: &mut impl Write) -> Result<(), String> {
    let handle = agent.sessions().ok_or("Session storage is unavailable")?;
    let listing = handle.store().list()?;
    if let Some(session) = listing
        .sessions
        .iter()
        .find(|session| session.id != handle.id())
    {
        writeln!(
            output,
            "Previous session: {} · {} · /resume",
            session.label(),
            session.age()
        )
        .map_err(|error| error.to_string())?;
    }
    // An upgrade can leave many sessions in an earlier format or storage
    // layout: say so once per kind. `/resume` still lists each one.
    let mut warnings = listing.warnings;
    for (reason, summary) in [
        (
            crate::sessions::UNSUPPORTED,
            "use an unsupported format or version",
        ),
        (
            crate::sessions::LEGACY,
            "use the storage layout of an earlier Jecode version",
        ),
    ] {
        let (unsupported, rest): (Vec<_>, Vec<_>) = warnings
            .into_iter()
            .partition(|warning| warning.ends_with(reason));
        warnings = rest;
        if unsupported.len() > 1 {
            writeln!(
                output,
                "{} saved sessions {summary}; files left unchanged",
                unsupported.len()
            )
            .map_err(|error| error.to_string())?;
        } else {
            warnings.extend(unsupported);
        }
    }
    for warning in warnings {
        writeln!(output, "{warning}").map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn resume(
    agent: &mut Agent,
    config: &SessionConfig,
    id: Option<&str>,
    input: &mut impl BufRead,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<(), String> {
    resume_with_selection(agent, config, id, None, input, output, status)
}

pub(super) fn resume_with_selection(
    agent: &mut Agent,
    config: &SessionConfig,
    id: Option<&str>,
    selection: Option<&crate::cli::Selection>,
    input: &mut impl BufRead,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<(), String> {
    let id = if let Some(id) = id {
        agent
            .sessions()
            .ok_or("Session storage is unavailable")?
            .store()
            .resolve(id)?
    } else {
        'listing: loop {
            let (sessions, warnings) = delete::sessions(agent)?;
            for warning in warnings {
                writeln!(status, "{}", agent.redact(&warning))
                    .map_err(|error| error.to_string())?;
            }
            let current = agent
                .sessions()
                .ok_or("Session storage is unavailable")?
                .id();
            writeln!(output, "Resume · current folder").map_err(|error| error.to_string())?;
            if sessions.is_empty() {
                writeln!(output, "No saved conversations.").map_err(|error| error.to_string())?;
            }
            for (index, session) in sessions.iter().enumerate() {
                writeln!(
                    output,
                    "{}. {} · {} · {}{}\n   {}",
                    index + 1,
                    session.label(),
                    crate::sessions::date_time(session.created),
                    agent.redact(&session.description()),
                    if session.id == current {
                        " · current"
                    } else {
                        ""
                    },
                    crate::sessions::masked_preview(&session.preview, &agent.redactor())
                )
                .map_err(|error| error.to_string())?;
            }
            loop {
                write!(output, "{}", if sessions.is_empty() {
                    "Press Enter or /cancel to close: "
                } else {
                    "Choose a number, code or session ID to resume, d NUMBER or d ID to delete (/cancel closes): "
                })
                    .and_then(|_| output.flush())
                    .map_err(|error| error.to_string())?;
                let Some(value) = read_line(input)? else {
                    return Ok(());
                };
                let value = value.trim();
                if value == "/cancel" || value.is_empty() {
                    return Ok(());
                }
                let (deleting, choice) = match value.strip_prefix("d ") {
                    Some(choice) => (true, choice.trim()),
                    None => (false, value),
                };
                let session = choice
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .and_then(|index| sessions.get(index))
                    .or_else(|| sessions.iter().find(|session| session.id == choice))
                    .or_else(|| {
                        if deleting {
                            return None;
                        }
                        let code = choice.strip_prefix('#').unwrap_or(choice);
                        sessions
                            .iter()
                            .find(|session| session.code.eq_ignore_ascii_case(code))
                    });
                if let Some(session) = session {
                    if deleting {
                        delete::confirm(agent, config, session, input, output)?;
                        continue 'listing;
                    }
                    if session.id == current {
                        writeln!(output, "Current conversation kept.")
                            .map_err(|error| error.to_string())?;
                        return Ok(());
                    }
                    break 'listing session.id.clone();
                }
                writeln!(output, "Choose a listed session or /cancel.")
                    .map_err(|error| error.to_string())?;
            }
        }
    };
    let result = match selection {
        Some(selection) => {
            crate::selection::resume(agent, &id, selection, &config.settings, &config.store)?
        }
        None => agent.resume(&id)?,
    };
    agent.record_local(&format!("/resume {id}"), &result);
    agent.save_session()?;
    let document = agent.sessions().unwrap().snapshot();
    for record in document.records() {
        match record {
            Record::Question { .. } => {}
            Record::ProcessUpdate { event }
            | Record::ProcessFinished { event }
            | Record::ProcessRootExited { event } => {
                writeln!(status, "{}", crate::console::restored_process_line(&event))
                    .map_err(|error| error.to_string())?;
            }
            Record::Collaboration { event } => {
                writeln!(status, "{}", crate::console::collaboration_line(&event))
                    .map_err(|error| error.to_string())?;
            }
            Record::TurnStart => {}
            Record::Text { role, text } => {
                if role == "user" {
                    writeln!(output, "\n> {text}")
                } else {
                    writeln!(output, "\n{text}")
                }
                .map_err(|error| error.to_string())?;
            }
            Record::Tool {
                name,
                arguments,
                summary,
                ..
            } => {
                writeln!(
                    status,
                    "[restored tool: {name}] {} · {summary}",
                    crate::events::description(&name, &arguments)
                )
                .map_err(|error| error.to_string())?;
            }
            Record::Local {
                command,
                result,
                details,
                ..
            } => {
                writeln!(output, "\n{command}\n  {result}").map_err(|error| error.to_string())?;
                for (key, value) in details {
                    writeln!(output, "  {key}  {value}").map_err(|error| error.to_string())?;
                }
            }
        }
    }
    if !document.input.draft.text.is_empty() || !document.input.draft.attachments.is_empty() {
        writeln!(
            output,
            "\nRecovered draft (not sent; {}):\n{}",
            if document.input.draft.attachments.is_empty() {
                "copy/edit before sending"
            } else {
                "open in the fullscreen composer to review or send"
            },
            document.input.draft.prompt().display()
        )
        .map_err(|error| error.to_string())?;
    }
    if let Some(draft) = &document.input.paused {
        writeln!(
            output,
            "\nPaused draft (not sent; {}):\n{}",
            if draft.attachments.is_empty() {
                "copy/edit before sending"
            } else {
                "open in the fullscreen composer to review or send"
            },
            draft.prompt().display()
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}
