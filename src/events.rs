use crate::json::Value;

#[derive(Debug, PartialEq)]
pub enum Event {
    UserQuestion {
        request: crate::ask::Request,
    },
    GoalProposal {
        proposal: crate::goal::Proposal,
    },
    /// Shown inline by the line-based CLI; the TUI reads the queue itself.
    PermissionRequest {
        request: crate::permissions::Request,
        waiting: usize,
    },
    Collaboration {
        event: Value,
    },
    Preparing,
    Waiting {
        model: String,
    },
    Message {
        text: String,
    },
    Reasoning,
    Working,
    Recovering {
        attempt: usize,
        delay: std::time::Duration,
        error: String,
        reason: Option<crate::backend::FailureReason>,
    },
    /// A terminal backend failure's redacted diagnostic and reason.
    BackendFailure {
        reason: crate::backend::FailureReason,
        diagnostic: String,
    },
    RecoveryFinished,
    RequestDiscarded,
    Maintenance {
        text: String,
    },
    ContextCompacted {
        text: String,
    },
    Streaming {
        text: String,
    },
    /// Messages submitted during the turn joined the conversation.
    Accepted {
        prompts: Vec<crate::attachments::Prompt>,
    },
    /// The provider's reported context count, capacity or configured threshold changed.
    Context(crate::context::Status),
    /// A response reported the input it was sent, cached input included, and
    /// the tokens it generated, reasoning included.
    Generated {
        input: usize,
        tokens: usize,
    },
    ToolStarted {
        id: String,
        name: String,
        arguments: Value,
    },
    ToolFinished {
        id: String,
        name: String,
        summary: String,
        result: Value,
    },
    ToolChanged {
        id: String,
        change: crate::file_change::Change,
    },
    /// Context for a running call, such as the permission decision.
    ToolNote {
        id: String,
        text: String,
    },
    /// A process's terminal transition reached the model. The TUI reads
    /// completions from its observer, which also sees them while idle.
    ProcessFinished {
        process: crate::tools::processes::Completion,
    },
    /// The root exited but the supervised boundary remains active.
    ProcessRootExited {
        process: crate::tools::processes::RootNotice,
    },
}

pub trait EventSink {
    fn emit(&mut self, event: Event) -> Result<(), String>;
}

impl<F: FnMut(Event) -> Result<(), String>> EventSink for F {
    fn emit(&mut self, event: Event) -> Result<(), String> {
        self(event)
    }
}

pub fn tool_summary(name: &str, result: &Value) -> String {
    outcome_summary(name, result)
}

fn counted(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn outcome_summary(name: &str, result: &Value) -> String {
    if name == "process" && result.get("type").and_then(Value::as_str) == Some("process_update") {
        let count = result.get("count").and_then(Value::as_usize).unwrap_or(1);
        let last = result
            .get("stdout")
            .and_then(Value::as_str)
            .and_then(|s| s.lines().last())
            .unwrap_or_default();
        return format!("{} · {last}", counted(count, "update"));
    }
    if name == "lsp" {
        return lsp::summary(result);
    }
    if name == "mcp" {
        let summary = crate::mcp::summary(result);
        return match result.get("outcome").and_then(Value::as_str) {
            Some("failed" | "unknown") => format!("error: {summary}"),
            _ => summary,
        };
    }
    if let Some(error) = result.get("error").and_then(Value::as_str) {
        return format!("error: {error}");
    }
    if name == "goal" {
        return crate::agent::goal_summary(result);
    }
    if name == "ask_user" {
        return match result.get("outcome").and_then(Value::as_str) {
            Some("answered") => "Answer received",
            Some("dismissed") => "No answer supplied",
            Some("cancelled") => "Question cancelled",
            Some("unavailable") => "Interactive input unavailable",
            _ => "Question finished",
        }
        .into();
    }
    if let Some(reason) = not_run(result) {
        return reason.into();
    }
    if name == "todo_list" {
        let revision = result
            .get("revision")
            .and_then(Value::as_usize)
            .unwrap_or(0);
        return if revision == 0 {
            "No plan yet".into()
        } else {
            let count = result
                .get("tasks")
                .and_then(Value::as_array)
                .map_or(0, <[Value]>::len);
            format!("{} · revision {revision}", counted(count, "task"))
        };
    }
    if matches!(name, "list" | "search") {
        let count_key = if name == "list" {
            "entries_returned"
        } else {
            "matches_returned"
        };
        let array_key = if name == "list" { "entries" } else { "matches" };
        let count = result
            .get(count_key)
            .and_then(Value::as_usize)
            .or_else(|| {
                result
                    .get(array_key)
                    .and_then(Value::as_array)
                    .map(<[Value]>::len)
            })
            .unwrap_or(0);
        let mut summary = if name == "list" {
            format!("{count} {}", if count == 1 { "entry" } else { "entries" })
        } else {
            format!("{count} {}", if count == 1 { "match" } else { "matches" })
        };
        if name == "search"
            && let Some(files) = result.get("files_searched").and_then(Value::as_usize)
        {
            summary.push_str(&format!(" in {}", counted(files, "file")));
        }
        let errors = result
            .get("errors_count")
            .and_then(Value::as_usize)
            .or_else(|| {
                result
                    .get("errors")
                    .and_then(Value::as_array)
                    .map(<[Value]>::len)
            })
            .unwrap_or(0);
        if errors > 0 {
            summary.push_str(&format!("; {}", counted(errors, "error")));
        }
        if let Some(next) = result.get("next_offset").and_then(Value::as_usize) {
            summary.push_str(&format!("; more from {next}"));
        } else if result.get("complete") == Some(&Value::Bool(false)) {
            summary.push_str("; partial");
        }
        return summary;
    }
    if name == "browser" {
        if let Some(path) = result.get("screenshot_path").and_then(Value::as_str) {
            return format!("screenshot saved to {path}");
        }
        if let Some(tabs) = result.get("tabs").and_then(Value::as_array) {
            return counted(tabs.len(), "tab");
        }
        if result.get("closed") == Some(&Value::Bool(true)) {
            return "closed".into();
        }
        if result.get("snapshot_path").is_some() {
            return "snapshot captured".into();
        }
        if result.get("logs_path").is_some() {
            return "logs saved".into();
        }
        for (key, summary) in [
            ("clicked", "clicked"),
            ("filled", "filled"),
            ("scrolled", "scrolled"),
            ("found", "found"),
        ] {
            if result.get(key) == Some(&Value::Bool(true)) {
                return summary.into();
            }
        }
        if let Some(key) = result.get("pressed").and_then(Value::as_str) {
            return format!("pressed {key}");
        }
        if result.get("value").is_some() {
            return "script evaluated".into();
        }
        if result.get("result").is_some() {
            return "DevTools call complete".into();
        }
        if let Some(url) = result.get("url").and_then(Value::as_str) {
            return format!("opened {url}");
        }
    }
    if name == "web" {
        if let Some(pages) = result.get("pages").and_then(Value::as_array) {
            let count = result
                .get("pages_in_call")
                .and_then(Value::as_usize)
                .unwrap_or(pages.len());
            let mut summary = format!("crawled {}", counted(count, "page"));
            let failed = pages
                .iter()
                .filter(|page| page.get("error").is_some())
                .count();
            if failed > 0 {
                if result.get("pages_truncated") == Some(&Value::Bool(true)) {
                    summary.push_str(&format!("; {failed} failed in preview"));
                } else {
                    summary.push_str(&format!("; {failed} failed"));
                }
            }
            if result.get("complete") == Some(&Value::Bool(true)) {
                summary.push_str("; complete");
            } else if let Some(queued) = result.get("queued").and_then(Value::as_usize) {
                summary.push_str(&format!("; {queued} queued"));
            }
            if result.get("manifest_repaired") == Some(&Value::Bool(true)) {
                summary.push_str("; manifest repaired");
            }
            return summary;
        }
        if let Some(status) = result.get("status") {
            let bytes = result.get("bytes").and_then(Value::as_usize).unwrap_or(0);
            return format!("HTTP {} · {bytes} bytes", status.encode());
        }
    }
    if name == "process"
        && let Some(processes) = result.get("processes").and_then(Value::as_array)
    {
        let running = processes
            .iter()
            .filter(|process| process_status(process) == Some("running"))
            .count();
        return format!("{} processes, {running} running", processes.len());
    }
    if let Some(status) = process_status(result) {
        let id = result
            .get("process_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        // A tree whose root already exited says so, live and when restored.
        let root = result
            .get("root_process")
            .filter(|root| root.get("status").and_then(Value::as_str) == Some("exited"))
            .map(|root| match root.get("exit_code") {
                Some(code) if *code != Value::Null => {
                    format!("root exited with code {}", code.encode())
                }
                _ => "root exited without an exit code".into(),
            });
        if status == "running"
            && let Some(root) = root
        {
            return format!("{root}; tree running · {id}");
        }
        return match status {
            "running" => format!(
                "{} · {id}",
                if matches!(name, "bash" | "exec") {
                    "started in background"
                } else {
                    "running at last check"
                }
            ),
            "stopping" => format!("stopping in background · {id}"),
            "exited" => format!(
                "exit {}",
                result
                    .get("exit_code")
                    .map_or_else(|| "unknown".into(), Value::encode)
            ),
            "timed_out" => "timed out".into(),
            status => status.into(),
        };
    }
    if name == "exec" && result.get("launch").and_then(Value::as_str) == Some("persistent") {
        let pid = result
            .get("pid")
            .map_or_else(|| "unknown".into(), Value::encode);
        return match result.get("application").and_then(Value::as_str) {
            Some("exited") => format!(
                "launched pid {pid}; exited with code {}",
                result
                    .get("exit_code")
                    .map_or_else(|| "unknown".into(), Value::encode)
            ),
            _ => format!("launched pid {pid}; running, not owned by Jecode"),
        };
    }
    if matches!(name, "bash" | "exec") {
        let mut summary = if result.get("cancelled") == Some(&Value::Bool(true)) {
            "cancelled".into()
        } else if result.get("timed_out") == Some(&Value::Bool(true)) {
            "timed out".into()
        } else {
            format!(
                "exit {}",
                result
                    .get("exit_code")
                    .map_or_else(|| "unknown".into(), Value::encode)
            )
        };
        if result.get("truncated") == Some(&Value::Bool(true)) {
            summary.push_str(if result.get("stdout_file").is_some() {
                "; full output saved"
            } else {
                "; output truncated"
            });
        }
        return summary;
    }
    if let Some(files) = result.get("files").and_then(Value::as_array)
        && let Some(mut summary) = batch::summary(name, files, result)
    {
        if let Some(saved) = result.get("saved_files").and_then(Value::as_usize) {
            summary.push_str(&format!("; {saved} saved to result_file"));
        }
        return summary;
    }
    if let Some(bytes) = result.get("bytes_written").and_then(Value::as_usize) {
        return format!("wrote {bytes} bytes");
    }
    if result.get("truncated") == Some(&Value::Bool(true)) {
        return "read; more lines available".into();
    }
    "complete".into()
}

/// Why a call never ran: denied, refused at this level, or stopped first. A
/// denial was the reader's own decision, and its `reason` tells the model how
/// to continue, so it reads as the decision.
pub fn not_run(result: &Value) -> Option<&str> {
    match result.get("outcome")?.as_str()? {
        "denied" => Some("Denied · nothing ran; the agent was told"),
        "unavailable" | "not_executed" => result
            .get("reason")
            .or_else(|| result.get("error"))?
            .as_str(),
        _ => None,
    }
}

/// The status of a persistent process result, if it is one.
pub fn process_status(result: &Value) -> Option<&str> {
    result
        .get("process_id")
        .and(result.get("status"))
        .and_then(Value::as_str)
}

mod batch;
mod description;
mod lsp;
pub use batch::file_changed;
pub use description::{description, edited, target};
pub(crate) use lsp::diagnostic_counts;

#[cfg(test)]
mod discovery_tests;

#[cfg(test)]
mod tests;
