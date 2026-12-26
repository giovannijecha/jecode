use super::jsonl;
use crate::{agent::Agent, attachments::Prompt, console::Console, json::Value};
use std::io::Write;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Format {
    Json,
    Text,
    Terminal,
}

impl Format {
    pub(super) fn select(json: bool, stdin: bool, stdout: bool, stderr: bool) -> Self {
        if json {
            Self::Json
        } else if stdin && stdout && stderr {
            Self::Terminal
        } else {
            Self::Text
        }
    }
}

pub(super) fn run(
    agent: &mut Agent,
    prompt: Prompt,
    format: Format,
    output: &mut impl Write,
    status: &mut impl Write,
) -> Result<(), String> {
    if format == Format::Json {
        let mut lines = jsonl::Lines::new(output, agent.redactor());
        let result = agent.run_turn(prompt, &mut lines);
        write_result(agent, &result, &mut lines)?;
        result
    } else {
        let mut console = Console::new(output, status);
        let result = agent.run_turn(prompt, &mut console);
        console.finish(result, agent.take_charge_summary())?;
        if format == Format::Terminal
            && let Some(handle) = agent.sessions()
        {
            let _ = writeln!(status, "{}", handle.resume_command());
        }
        Ok(())
    }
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
        ("mode", Value::string(agent.modes().current().id())),
    ];
    if let Err(error) = result {
        fields.push(("error", Value::string(error)));
    }
    lines.write(Value::entries(fields))
}

#[cfg(test)]
mod tests;
