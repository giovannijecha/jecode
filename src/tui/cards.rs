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
    nonzero: Option<usize>,
}

impl Trace {
    pub fn record(&mut self, index: usize, nonzero: bool) {
        if self.count == 0 || index < self.first {
            self.first = index;
        }
        self.last = self.last.max(index);
        self.count += 1;
        if nonzero {
            self.nonzero = self.nonzero.max(Some(index));
        }
    }

    pub fn rows(&self, items: &[Item], columns: usize) -> Vec<Line> {
        if self.count == 0 {
            return Vec::new();
        }
        let focus = self.nonzero.unwrap_or(self.last);
        let other = if focus == self.last {
            self.first
        } else {
            self.last
        };
        let (label, facts) = receipt(&items[focus]);
        let more = |shown| {
            if self.count > shown {
                format!(" · +{}", self.count - shown)
            } else {
                String::new()
            }
        };
        if self.count > 1 {
            let (second, tail) = receipt(&items[other]);
            let pair = if other < focus {
                format!("↳ {second}{tail} · {label}{facts}{}", more(2))
            } else {
                format!("↳ {label}{facts} · {second}{tail}{}", more(2))
            };
            if text::cells(&pair) <= columns {
                return vec![Line::new(&pair, DIM)];
            }
        }
        let mut tail = format!("{facts}{}", more(1));
        if text::cells(&tail) + 10 > columns {
            tail = facts;
        }
        let room = columns.saturating_sub(2 + text::cells(&tail));
        let label = text::ellipsize(&label, room.max(1));
        vec![Line::new(&format!("↳ {label}{tail}"), DIM).shortened(columns)]
    }
}

pub fn exit(result: &Value) -> Option<i64> {
    match result.get("exit_code")? {
        Value::Number(value) => value.parse().ok(),
        _ => None,
    }
}

fn receipt(item: &Item) -> (String, String) {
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
    let mut facts = if let Some(code) = exit(result) {
        format!(" · exit {code}")
    } else if let Some(code) = result.get("root_process").and_then(exit) {
        format!(" · root exit {code}")
    } else if result.get("timed_out") == Some(&Value::Bool(true)) {
        " · timed out".into()
    } else if result.get("cancelled") == Some(&Value::Bool(true)) {
        " · cancelled".into()
    } else if let Some(count) = result
        .get("count")
        .and_then(Value::as_usize)
        .filter(|_| result.get("type").and_then(Value::as_str) == Some("process_update"))
    {
        format!(" · {}", text::counted(count, "update"))
    } else if result.get("exit_code") == Some(&Value::Null) {
        " · exit unknown".into()
    } else if result.get("error").and_then(Value::as_str).is_some() {
        " · error".into()
    } else {
        String::new()
    };
    if let Some(elapsed) = presentation.duration() {
        facts.push_str(" · ");
        facts.push_str(&activity::duration(elapsed));
    }
    (label, facts)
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
        "bash" => push(field("command")),
        "exec" => {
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
            let url = field("url");
            if let Some((_, rest)) = url.split_once("://") {
                let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
                push(authority.rsplit('@').next().unwrap_or_default());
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
