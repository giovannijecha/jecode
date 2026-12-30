//! Live feedback and transient notices have separate slots. Only the active
//! phase animates; elapsed time and interruption hints stay still.
use super::panel;
use crate::tui::{
    activity,
    feedback::{DRAFT_PAUSED, Feedback},
    line::Line,
    motion,
    state::{Kind, State},
    text,
    theme::{BAD, DIM, MUTED, STRONG, WARNING},
};
use std::time::Instant;

pub(super) fn row(state: &State, columns: usize) -> Line {
    let progress = state.current_progress();
    let stopping = state
        .activity
        .as_ref()
        .is_some_and(|activity| activity.stopping);
    let left = if stopping {
        Line::new("Stopping", MUTED)
    } else if let Some(recovery) = state.recovery.as_ref() {
        let mut line = Line::new(&countdown(recovery.until), WARNING);
        if recovery.text != "Reconnecting" {
            line.push(&format!(" · {}", text::clean(&recovery.text)), DIM);
        }
        line
    } else if progress.is_some() || state.activity.is_some() {
        let (action, rest) = if let Some(progress) = progress {
            let label = text::clean(&progress.text);
            let at = label.find(" · ").unwrap_or(label.len());
            (label[..at].to_owned(), label[at..].to_owned())
        } else {
            let action = verb(state);
            let at = action.find(" · ").unwrap_or(action.len());
            (action[..at].to_owned(), action[at..].to_owned())
        };
        let mut line = motion::shimmer(&action, motion::frame(), false);
        line.push(&rest, MUTED);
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

/// Current turn phase shown in the live status row.
pub(super) fn verb(state: &State) -> String {
    match state.status.trim_end_matches(['.', '…']) {
        "" | "Ready" => "Working".into(),
        phase => phase.into(),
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
