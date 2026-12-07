//! Goal inspection and confirmations for the line-based chat.

use crate::{
    agent::Agent,
    goal::{self, Command, Decision, Goal, Observer, Proposal, Status},
    input::read_line,
    redact::Redactor,
};
use std::io::{BufRead, Write};

pub(super) fn command(
    agent: &Agent,
    arguments: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), String> {
    let goals = agent.goals();
    let redactor = agent.redactor();
    let notice = match goal::command(arguments) {
        Command::Show => return show(&goals, &redactor, output),
        Command::Set(text) => {
            let objective = goal::objective(text)?;
            if let Some(current) = goals.current() {
                if current.objective == redactor.text(objective) {
                    return Err("Same objective; nothing to replace".into());
                }
                match confirm(&current, objective, None, &redactor, input, output)? {
                    Decision::Replace => {
                        let goal = goals.replace(current.revision, objective)?;
                        if goal.status == Status::Active {
                            "Goal replaced · work continues toward it"
                        } else {
                            "Goal replaced · stays paused; /goal resume starts it"
                        }
                    }
                    Decision::Keep | Decision::Close => "Current Goal kept.",
                }
            } else {
                goals.create(objective)?;
                "Goal started."
            }
        }
        Command::Pause => {
            if !goals.pause("by you")? {
                return Err(goals.current().map_or_else(no_goal, |goal| {
                    format!("Goal is not running ({}).", goal.status.id())
                }));
            }
            "Goal paused · /goal resume continues"
        }
        Command::Resume => {
            goals.resume()?;
            "Goal resumed."
        }
        Command::Clear => {
            if !goals.clear()? {
                return Err(no_goal());
            }
            "Goal cleared · the conversation stays"
        }
    };
    writeln!(output, "{notice}").map_err(|error| error.to_string())
}

fn no_goal() -> String {
    "No Goal in this conversation. /goal <text> sets one and starts it.".into()
}

fn show(goals: &Observer, redactor: &Redactor, output: &mut impl Write) -> Result<(), String> {
    let Some(goal) = goals.current() else {
        return writeln!(output, "{}", no_goal()).map_err(|error| error.to_string());
    };
    writeln!(
        output,
        "Goal · {} · turns: {}",
        goal.status.label(),
        goal.turns
    )
    .map_err(|error| error.to_string())?;
    field(output, redactor, "Objective", &goal.objective)?;
    if let Some(detail) = &goal.detail {
        let label = match goal.status {
            Status::Active => "Latest",
            Status::Paused | Status::Blocked => "Reason",
            Status::Completed => "Outcome",
        };
        field(output, redactor, label, detail)?;
    }
    Ok(())
}

pub(super) fn answer(
    goals: &Observer,
    proposal: &Proposal,
    redactor: &Redactor,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), String> {
    let decision = confirm(
        &proposal.current,
        &proposal.objective,
        Some(proposal.reason.as_deref()),
        redactor,
        input,
        output,
    )?;
    goals.answer(&proposal.id, decision)
}

/// The outer option indicates a model proposal, with or without a reason.
fn confirm(
    current: &Goal,
    proposed: &str,
    model_reason: Option<Option<&str>>,
    redactor: &Redactor,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Decision, String> {
    writeln!(
        output,
        "\nReplace Goal{}",
        if model_reason.is_some() {
            " · from the model"
        } else {
            ""
        }
    )
    .map_err(|error| error.to_string())?;
    field(output, redactor, "Current", &current.objective)?;
    field(output, redactor, "Proposed", proposed)?;
    if let Some(reason) = model_reason.flatten() {
        field(output, redactor, "Reason", reason)?;
    }
    let effect = match current.status {
        Status::Active => "Save it; work continues toward it",
        Status::Paused => "Save it; the Goal stays paused",
        Status::Blocked | Status::Completed => "Save it as paused; /goal resume starts it",
    };
    writeln!(
        output,
        "  1 Replace · {effect}\n  2 Keep current · Nothing changes"
    )
    .map_err(|error| error.to_string())?;
    loop {
        write!(output, "Choose 1 or 2 (/cancel closes): ")
            .and_then(|()| output.flush())
            .map_err(|error| error.to_string())?;
        let Some(line) = read_line(input)?.filter(|line| line.ends_with('\n')) else {
            return Ok(Decision::Close);
        };
        match line.trim() {
            "1" => return Ok(Decision::Replace),
            "2" => return Ok(Decision::Keep),
            "/cancel" => return Ok(Decision::Close),
            _ => writeln!(output, "No choice made. Type 1, 2 or /cancel.")
                .map_err(|error| error.to_string())?,
        }
    }
}

fn field(
    output: &mut impl Write,
    redactor: &Redactor,
    label: &str,
    text: &str,
) -> Result<(), String> {
    let text = redactor.text(text);
    writeln!(output, "  {label}:").map_err(|error| error.to_string())?;
    for line in text.lines() {
        let line: String = line.chars().filter(|ch| !ch.is_control()).collect();
        writeln!(output, "    {line}").map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
