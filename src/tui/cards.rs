//! A Trace is one neutral receipt for adjacent calls, not their output. Only
//! the first item draws. Retain the individual records for replay and export.
use super::{activity, line::Line, state::Item, text, theme::DIM};
use crate::json::Value;

mod presentation;
pub use presentation::Presentation;

/// Record a bounded sample in call order, independent of completion order.
/// A nonzero exit must not disappear behind a later read or successful retry.
#[derive(Default)]
pub struct Trace {
    count: usize,
    first: usize,
    last: usize,
    focus: (Priority, usize),
}

impl Trace {
    pub fn record(&mut self, index: usize, priority: Priority) {
        if self.count == 0 || index < self.first {
            self.first = index;
        }
        self.last = self.last.max(index);
        self.count += 1;
        self.focus = self.focus.max((priority, index));
    }

    pub fn rows(&self, items: &[Item], columns: usize) -> Vec<Line> {
        if self.count == 0 {
            return Vec::new();
        }
        let focus = self.focus.1;
        let other = if focus == self.last {
            self.first
        } else {
            self.last
        };
        let (label, outcome, time) = receipt(&items[focus]);
        let more = |shown| {
            if self.count > shown {
                format!(" · +{}", self.count - shown)
            } else {
                String::new()
            }
        };
        if self.count > 1 {
            let (second, status, elapsed) = receipt(&items[other]);
            let pair = if other < focus {
                format!(
                    "↳ {second}{status}{elapsed} · {label}{outcome}{time}{}",
                    more(2)
                )
            } else {
                format!(
                    "↳ {label}{outcome}{time} · {second}{status}{elapsed}{}",
                    more(2)
                )
            };
            if text::cells(&pair) <= columns {
                return vec![Line::new(&pair, DIM)];
            }
        }
        // Drop timing before hiding the count or cutting an exit code in half.
        let count = more(1);
        let mut tail = format!("{outcome}{time}{count}");
        if text::cells(&tail) + 10 > columns {
            tail = format!("{outcome}{count}");
        }
        if text::cells(&tail) + 6 > columns {
            tail = outcome;
        }
        let room = columns.saturating_sub(2 + text::cells(&tail));
        if room < 2 && !tail.is_empty() {
            let status = tail.trim_start_matches(" · ");
            if text::cells(status) + 2 <= columns {
                return vec![Line::new(&format!("↳ {status}"), DIM)];
            }
            // No room for the whole status; never show a different exit code.
            return vec![Line::new(&format!("↳ {label}"), DIM).shortened(columns)];
        }
        let label = text::ellipsize(&label, room.max(1));
        vec![Line::new(&format!("↳ {label}{tail}"), DIM).shortened(columns)]
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    #[default]
    Routine,
    Problem,
    Nonzero,
}

pub fn priority(name: &str, result: &Value) -> Priority {
    if reported_exit(result).is_some_and(|(_, code)| code != 0) {
        Priority::Nonzero
    } else if problem(name, result).is_some() {
        Priority::Problem
    } else {
        Priority::Routine
    }
}

fn reported_exit(result: &Value) -> Option<(&'static str, i64)> {
    fn exit(result: &Value) -> Option<i64> {
        match result.get("exit_code")? {
            Value::Number(value) => value.parse().ok(),
            _ => None,
        }
    }
    exit(result)
        .map(|code| ("exit", code))
        .or_else(|| exit(result.get("root_process")?).map(|code| ("root exit", code)))
}

// A terminal outcome belongs to the whole process tree. An earlier root
// exit (even zero) cannot turn a timeout, stop or delivery error into success.
fn problem(name: &str, result: &Value) -> Option<&'static str> {
    match result.get("outcome").and_then(Value::as_str) {
        Some("denied" | "unavailable" | "not_executed") => return Some("not run"),
        Some("unknown") => return Some("outcome unknown"),
        _ => {}
    }
    let status = crate::events::process_status(result);
    if status == Some("timed_out") || result.get("timed_out") == Some(&Value::Bool(true)) {
        Some("timed out")
    } else if status == Some("stopped") {
        Some("stopped")
    } else if status == Some("unknown") {
        Some("outcome unknown")
    } else if result.get("cancelled") == Some(&Value::Bool(true)) {
        Some("cancelled")
    } else if result.get("error").is_some()
        || (name == "edit" && crate::conversation::outcome::is_error(name, result))
        || (name == "web" && crate::web::http_error(result))
        || (matches!(name, "list" | "search" | "web")
            && result.get("errors_count").and_then(Value::as_usize) > Some(0))
    {
        Some("error")
    } else if result.get("exit_code") == Some(&Value::Null) {
        Some("exit unknown")
    } else {
        None
    }
}

fn receipt(item: &Item) -> (String, String, String) {
    let Item::Tool {
        name,
        arguments,
        result: Some(result),
        presentation,
        ..
    } = item
    else {
        unreachable!("only completed tools enter a trace")
    };
    let label = operation(name, arguments, result);
    let code = reported_exit(result);
    let facts = if let Some(issue) = problem(name, result) {
        match code {
            Some((kind, code)) if code != 0 => format!(" · {issue} · {kind} {code}"),
            _ => format!(" · {issue}"),
        }
    } else if let Some((kind, code)) = code {
        format!(" · {kind} {code}")
    } else if let Some(count) = result
        .get("count")
        .and_then(Value::as_usize)
        .filter(|_| result.get("type").and_then(Value::as_str) == Some("process_update"))
    {
        format!(" · {}", text::counted(count, "update"))
    } else {
        String::new()
    };
    let time = presentation
        .duration()
        .map(|elapsed| format!(" · {}", activity::duration(elapsed)))
        .unwrap_or_default();
    (label, facts, time)
}

// Only use operational fields of the already-masked event. Never serialize
// arbitrary arguments, bodies, headers, stdin, environment or output here.
fn operation(name: &str, args: &Value, result: &Value) -> String {
    let field = |key| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let mut label = String::new();
    let mut push = |value: &str| {
        if value.is_empty() || label.len() >= 512 {
            return;
        }
        if !label.is_empty() {
            label.push(' ');
        }
        let end = value.floor_char_boundary(value.len().min(512));
        label.push_str(&text::clean(&value[..end]).replace('\n', " "));
        if end < value.len() {
            label.push('…');
        }
    };
    push(name);
    match name {
        "bash" if args.get("executable").is_none() => push(field("command")),
        "bash" | "exec" => {
            push(field("executable"));
            if let Some(args) = args.get("args").and_then(Value::as_array) {
                for arg in args.iter().take(12).filter_map(Value::as_str) {
                    push(arg);
                }
                if args.len() > 12 {
                    push("…");
                }
            }
        }
        "read" | "write" | "list" => push(field("path")),
        "edit" => {
            if let Some(files) = args.get("files").and_then(Value::as_array) {
                push(&text::counted(files.len(), "file"));
            } else {
                push(field("path"));
            }
        }
        "search" => {
            push(field("query"));
            push(field("path"));
        }
        "browser" | "web" => {
            push(field("action"));
            if let Some(host) = text::url_host(field("url")) {
                push(host);
            }
        }
        "process" => {
            push(field("action"));
            push(if field("command").is_empty() {
                field("process_id")
            } else {
                field("command")
            });
        }
        "collaboration" => {
            push(field("label"));
            push(
                result
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
        }
        "agent" => {
            push(field("action"));
            push(field("id"));
        }
        _ => push(field("action")),
    }
    label
}
