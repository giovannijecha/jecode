//! Live feedback and transient notices have separate slots. Only the active
//! verb animates; targets, elapsed time and interruption hints stay still.
use super::panel;
use crate::{
    json::Value,
    tui::{
        activity,
        feedback::{DRAFT_PAUSED, Feedback},
        line::Line,
        motion,
        state::{Item, Kind, State},
        text,
        theme::{BAD, DIM, MUTED, STRONG, WARNING},
    },
};
use std::time::Instant;

pub(super) fn row(state: &State, columns: usize) -> Line {
    let progress = state.current_progress();
    let stopping = state
        .activity
        .as_ref()
        .is_some_and(|activity| activity.stopping);
    let tool = !stopping
        && progress.is_none()
        && state
            .items
            .iter()
            .rev()
            .take_while(|item| matches!(item, Item::Tool { .. }))
            .any(|item| matches!(item, Item::Tool { result: None, .. }));
    let left = if stopping {
        Line::new("Stopping", MUTED)
    } else if let Some(recovery) = state.recovery.as_ref() {
        let mut line = Line::new(&countdown(recovery.until), WARNING);
        if recovery.text != "Reconnecting" {
            line.push(&format!(" · {}", text::clean(&recovery.text)), DIM);
        }
        line
    } else if progress.is_some() || state.activity.is_some() {
        let label = progress.map_or_else(|| verb(state), |progress| text::clean(&progress.text));
        let mut line = Line::default();
        let (action, rest) = if tool {
            line.push("↳ ", MUTED);
            label.split_at(label.find(' ').unwrap_or(label.len()))
        } else {
            label.split_at(label.find(" · ").unwrap_or(label.len()))
        };
        line = line.append(motion::shimmer(action, motion::frame(), false));
        line.push(rest, MUTED);
        line
    } else {
        return Line::default();
    };
    let Some(activity) = &state.activity else {
        return left.shortened(columns);
    };
    let mut time = activity::duration(activity.elapsed());
    if !stopping {
        time.push_str(if columns < 60 {
            " · Esc stop"
        } else {
            " · Esc interrupt"
        });
    }
    let width = text::cells(&time);
    if width + 12 > columns {
        return left.shortened(columns);
    }
    let mut line = left.shortened(columns - width - 2);
    line.push(
        &" ".repeat(columns.saturating_sub(width + panel::cells(&line))),
        DIM,
    );
    line.push(&time, DIM);
    line
}

pub(super) fn notice(state: &State, columns: usize) -> Option<Line> {
    let n = priority(state)?;
    let color = match n.kind {
        Kind::Error => BAD,
        Kind::Warning => WARNING,
        _ => MUTED,
    };
    let (subject, mut details) = facts(n);
    if state.queue.paused.is_none() {
        details.retain(|d| d.plain() != DRAFT_PAUSED);
    }
    let mut line = Line::new(&subject, color);
    for fact in details {
        line.push(" · ", DIM);
        line = line.append(fact);
    }
    if let Some((key, label)) = n.action {
        let suffix = format!(" · {key} {label}");
        line = line.shortened(columns.saturating_sub(text::cells(&suffix)));
        line.push(&suffix, STRONG);
    }
    Some(line.shortened(columns))
}

pub(super) fn priority(state: &State) -> Option<&Feedback> {
    [&state.ending, &state.notice, &state.copy_notice]
        .into_iter()
        .flatten()
        .filter(|n| !n.in_progress())
        .max_by_key(|n| (rank(n), n.action.is_some()))
}

fn rank(notice: &Feedback) -> u8 {
    match notice.kind {
        Kind::Error => 2,
        Kind::Warning => 1,
        _ => 0,
    }
}

/// `Subject · fact · fact`, or `Subject: fact`: the label and its facts.
/// A known setting change reads `old → new` with the new value strong.
fn facts(notice: &Feedback) -> (String, Vec<Line>) {
    let (subject, mut rest) = split(&notice.text);
    let value = text::clean(&notice.text);
    let colon = value[subject.len()..].starts_with(": ");
    if notice.change
        && colon
        && let Some(first) = rest.first_mut()
        && let Some((from, to)) = first.plain().split_once(" → ")
    {
        let mut line = Line::new(&format!("{from} → "), DIM);
        line.push(to, STRONG);
        *first = line;
    }
    (subject, rest)
}

/// The subject ends at the first ` · ` or `: `; the rest splits at ` · `.
fn split(value: &str) -> (String, Vec<Line>) {
    let value = text::clean(value);
    let at = [value.find(" · "), value.find(": ")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(value.len());
    let rest = value[at..]
        .strip_prefix(" · ")
        .or_else(|| value[at..].strip_prefix(": "))
        .unwrap_or("");
    let facts = rest
        .split(" · ")
        .filter(|fact| !fact.is_empty())
        .map(|fact| Line::new(fact, DIM))
        .collect();
    (value[..at].into(), facts)
}

/// `Retrying in 4s`, counting up to the next attempt.
fn countdown(until: Option<Instant>) -> String {
    let left = until.map(|until| until.saturating_duration_since(Instant::now()));
    match left.filter(|left| !left.is_zero()) {
        Some(left) => format!(
            "Retrying in {}s",
            left.as_secs() + u64::from(left.subsec_nanos() > 0)
        ),
        None => "Retrying".into(),
    }
}

/// Name the running calls, or the turn's phase between calls.
pub(super) fn verb(state: &State) -> String {
    let mut running = state.items.iter().rev().filter_map(|item| match item {
        Item::Tool {
            name,
            arguments,
            result: None,
            ..
        } => Some((name.as_str(), arguments)),
        _ => None,
    });
    if let Some((name, arguments)) = running.next() {
        return if running.next().is_some() {
            format!(
                "{} tools running",
                state
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::Tool { result: None, .. }))
                    .count()
            )
        } else {
            tool_label(name, arguments)
        };
    }
    match state.status.trim_end_matches(['.', '…']) {
        "" | "Ready" => "Working".into(),
        phase => phase.into(),
    }
}

/// The longest target a label shows before the row shortens it.
const TARGET: usize = 32;

pub(super) fn tool_label(name: &str, arguments: &Value) -> String {
    let field = |key| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
    };
    let short = |value: &str| {
        let first = value
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("");
        text::ellipsize(&text::clean(first.trim()), TARGET)
    };
    let file = |key| {
        let path = field(key);
        short(
            path.rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .unwrap_or(path),
        )
    };
    let host = |value: &str| short(text::url_host(value).unwrap_or_default());
    let labelled = |verb: &str, target: String| {
        if target.is_empty() {
            verb.to_string()
        } else {
            format!("{verb} {target}")
        }
    };
    match name {
        "list" => labelled(
            "Listing",
            if field("path").is_empty() {
                ".".into()
            } else {
                file("path")
            },
        ),
        "search" => labelled("Searching", short(field("query"))),
        "read" => match field("path").strip_prefix("skill:") {
            Some(skill) => labelled(
                "Loading skill",
                short(skill.strip_suffix("/SKILL.md").unwrap_or(skill)),
            ),
            None => labelled("Reading", file("path")),
        },
        "edit" => match crate::events::edited(arguments).as_slice() {
            [] => labelled("Editing", file("path")),
            [path] => labelled(
                "Editing",
                short(path.rsplit(['/', '\\']).next().unwrap_or(path)),
            ),
            paths => format!("Editing {} files", paths.len()),
        },
        "write" => labelled("Writing", file("path")),
        "bash" if !field("executable").is_empty() => {
            labelled("Starting", short(&crate::events::target(name, arguments)))
        }
        "bash" => labelled("Running", short(field("command"))),
        "exec" => labelled("Starting", short(&crate::events::target(name, arguments))),
        "process" => {
            let verb = match field("action") {
                "list" => return "Listing processes".into(),
                "poll" => "Polling",
                "stop" => "Stopping",
                "write" => "Writing to",
                "resize" => "Resizing",
                "interrupt" => "Interrupting",
                _ => "Checking",
            };
            labelled(verb, short(field("process_id")))
        }
        "web" if !field("url").is_empty() => labelled("Fetching", host(field("url"))),
        "web" => "Searching the web".into(),
        "browser" if !field("url").is_empty() => labelled("Browsing", host(field("url"))),
        "browser" => "Browsing".into(),
        other => labelled("Running", short(other)),
    }
}

/// The style a test reads from the first span containing `value`.
#[cfg(test)]
pub(super) fn style_of(line: &Line, value: &str) -> Option<crate::tui::theme::Style> {
    line.spans
        .iter()
        .find(|span| span.text.contains(value))
        .map(|span| span.style)
}

#[cfg(test)]
mod tests;
