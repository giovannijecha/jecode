use super::jsonl;
use crate::{
    agent::Agent, attachments::Prompt, cli::GoalStart, console::Console, events::EventSink,
    goal::Status, json::Value,
};
use std::io::Write;

/// A headless run owns the initial turn, any Goal continuations and title work.
pub(super) fn run(
    agent: &mut Agent,
    prompt: Prompt,
    start: Option<&GoalStart>,
    json: bool,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<(), String> {
    let (result, goal_run) = if json {
        let mut lines = jsonl::Lines::new(output, agent.redactor());
        let (result, goal_run) = execute(agent, prompt, start, &mut lines);
        write_result(agent, &result, &mut lines)?;
        (result, goal_run)
    } else {
        execute(agent, prompt, start, &mut Console::new(output, status))
    };
    result?;
    if goal_run {
        match agent.goals().current() {
            Some(goal) if goal.status == Status::Completed => {}
            Some(goal) => return Err(format!("Goal did not complete ({}).", goal.status.id())),
            None => return Err("Goal did not complete: no current Goal.".into()),
        }
    }
    Ok(())
}

fn execute(
    agent: &mut Agent,
    prompt: Prompt,
    start: Option<&GoalStart>,
    events: &mut impl EventSink,
) -> (Result<(), String>, bool) {
    agent.set_single_run();
    let goals = agent.goals();
    goals.set_available(false);
    let had_goal = goals.current().is_some();
    let started = match start {
        Some(GoalStart::Create(objective)) => goals.create(objective).map(|_| ()),
        Some(GoalStart::Resume) if agent.has_pending_question() => {
            Err("Answer or dismiss the pending question in chat before resuming the Goal".into())
        }
        Some(GoalStart::Resume) => goals.resume().map(|_| ()),
        None => Ok(()),
    };
    let turn = started.and_then(|()| {
        if start.is_some() && prompt.is_empty() {
            Ok(())
        } else {
            agent.run_turn(prompt, events)
        }
    });
    // The model can create a Goal during the first turn. A saved Goal that
    // was opened without the opt-in is context, not a request to resume it.
    let goal_run = start.is_some() || !had_goal && goals.current().is_some();
    let result = turn.and_then(|()| {
        if goal_run {
            while agent.continue_goal(events)? {}
        }
        Ok(())
    });
    let naming = agent.finish_single_run();
    let result = match (result, naming) {
        (Err(error), Err(naming)) => Err(format!("{error}\n{naming}")),
        (result, naming) => result.and(naming),
    };
    (result, goal_run)
}

fn write_result(
    agent: &Agent,
    result: &Result<(), String>,
    lines: &mut jsonl::Lines<'_, impl Write>,
) -> Result<(), String> {
    let mut fields = vec![
        ("type", Value::string("result")),
        (
            "status",
            Value::string(if result.is_ok() {
                "completed"
            } else {
                "failed"
            }),
        ),
        (
            "session_id",
            Value::optional(agent.sessions().map(|handle| handle.id())),
        ),
        ("provider", Value::string(agent.backend_id())),
        ("model", Value::string(agent.model())),
        ("effort", Value::string(agent.effort().name())),
        (
            "permissions",
            Value::string(agent.permissions().level().id()),
        ),
    ];
    if let Err(error) = result {
        fields.push(("error", Value::string(error)));
    }
    if let Some(goal) = agent.goals().current() {
        fields.push(("goal", goal.value()));
    }
    lines.write(Value::entries(fields))
}

#[cfg(test)]
mod goal_tests;
#[cfg(test)]
mod tests;
