//! The status row: one row above the dock's owner for every turn state and notice, as
//! text. The two-cell glyph, one space, the label, `dim` facts joined by ` · ` and
//! dropped from the right, then an optional key ending two cells from the edge, which
//! drops after the facts. The Goal tag is the last right-hand item, and yields
//! to the action key. The glyph carries the state, so a failure reads by its colour.
use super::panel;
use crate::{
    goal::Status,
    json::Value,
    tui::{
        activity,
        feedback::{DRAFT_PAUSED, Ending, Feedback},
        line::Line,
        motion,
        state::{Item, Kind, State},
        text,
        theme::{ACCENT, BAD, BODY, DIM, GOOD, MUTED, STRONG, WARNING},
    },
};
use std::time::Instant;

/// The narrowest a lone fact is shortened to before it drops.
const FACT_MIN: usize = 6;
/// The narrowest a label is shortened to so its first fact fits.
const LABEL_MIN: usize = 12;
/// What precedes the label: the two-cell glyph and its gap.
const GLYPH_CHROME: usize = 3;

/// `escape` says whether Esc interrupts the turn from here: not while a
/// panel or a draft edit holds it.
pub(super) fn row(state: &State, columns: usize, escape: bool) -> Line {
    let frame = motion::frame();
    let goal_tag = state.goal.as_ref().map(|goal| goal_tag(goal.status));
    let tag = goal_tag.as_ref();
    let stopping = state
        .activity
        .as_ref()
        .is_some_and(|activity| activity.stopping);
    let model_confirmation = !stopping
        && state
            .goal_confirmation
            .as_ref()
            .is_some_and(|shown| shown.is_model());
    let approval = state.permission.is_some() && !stopping;
    let question = state.question.is_some() && !stopping;
    if !model_confirmation && let Some(notice) = shown_notice(state, approval || question) {
        return notice_row(notice, columns, tag.filter(|_| !notice.about_goal));
    }
    if approval {
        return waiting("Waiting for permission", columns, None, tag);
    }
    if question || model_confirmation {
        let hint = (question && state.ask_panel.is_none() && !model_confirmation).then(|| {
            let mut hint = panel::keycap("/ask");
            hint.push(" answer", DIM);
            hint
        });
        return waiting("Waiting for you", columns, hint, tag);
    }
    let running = state
        .activity
        .as_ref()
        .filter(|activity| !activity.stopping);
    let time = state
        .activity
        .as_ref()
        .map(|activity| activity::duration(activity.elapsed()));
    let mut facts = Vec::new();
    if escape && running.is_some() {
        facts.push(Line::new("Esc interrupt", DIM));
    }
    facts.extend(time.as_deref().map(|time| Line::new(time, DIM)));
    let stopping = state
        .activity
        .as_ref()
        .is_some_and(|activity| activity.stopping);
    if let Some(recovery) = state.recovery.as_ref().filter(|_| !stopping) {
        // `Rate limited · attempt 2 · cause` reads `attempt 2 · Rate limited · cause`.
        let (subject, mut rest) = split(&recovery.text);
        if subject != "Reconnecting" {
            rest.insert(rest.len().min(1), Line::new(&subject, DIM));
        }
        facts.extend(rest);
        let label = Line::new(&countdown(recovery.until), WARNING);
        return fitted(
            motion::caret(frame, Some(WARNING)),
            label,
            facts,
            None,
            tag,
            columns,
        );
    }
    if let Some(activity) = &state.activity {
        let progress = state.current_progress().filter(|_| !activity.stopping);
        let label = match progress {
            Some(progress) => {
                let (subject, rest) = split(&progress.text);
                facts.extend(rest);
                subject
            }
            None if activity.stopping => "Stopping".into(),
            None => verb(state),
        };
        if progress.is_none() && !activity.stopping {
            facts.extend(
                [
                    activity::sent(activity.sent),
                    activity::generated(activity.generated),
                ]
                .into_iter()
                .flatten()
                .map(|tokens| Line::new(&tokens, DIM)),
            );
        }
        return fitted(
            motion::caret(frame, None),
            motion::shimmer(&label, frame, false),
            facts,
            None,
            tag,
            columns,
        );
    }
    if let Some(progress) = state.current_progress() {
        let (subject, rest) = split(&progress.text);
        return fitted(
            motion::caret(frame, None),
            motion::shimmer(&subject, frame, false),
            rest,
            None,
            tag,
            columns,
        );
    }
    if let Some(ending) = &state.ending {
        return ending_row(state, ending, columns, tag);
    }
    let mut row = Line::default();
    if let Some(tag) = tag.filter(|tag| panel::cells(tag) + 2 <= columns) {
        row = with_trailing(row, tag, columns - 2);
    }
    row
}

fn goal_tag(status: Status) -> Line {
    let mut tag = Line::new("Goal ", MUTED);
    tag.push(
        &status.label().to_ascii_lowercase(),
        super::goal::ink(status),
    );
    tag
}

/// The last turn outcome. It outlasts its paused draft once Up takes the
/// draft back, so that fact shows only while the draft is still paused.
fn ending_row(state: &State, ending: &Feedback, columns: usize, tag: Option<&Line>) -> Line {
    let (subject, mut facts) = facts(ending);
    if state.queue.paused.is_none() {
        facts.retain(|fact| fact.plain() != DRAFT_PAUSED);
    }
    outcome_row(ending, subject, facts, columns, tag)
}

/// The result, warning or error on screen: the more severe of the two
/// slots, the copy slot on a tie.
fn shown_notice(state: &State, waiting: bool) -> Option<&Feedback> {
    let settled = [&state.notice, &state.copy_notice].map(|slot| {
        slot.as_ref()
            .filter(|notice| !(notice.in_progress() || waiting && notice.about_goal))
    });
    match (settled[0], settled[1]) {
        (Some(notice), Some(copy)) if rank(notice) > rank(copy) => Some(notice),
        (notice, copy) => copy.or(notice),
    }
}

fn rank(notice: &Feedback) -> u8 {
    match notice.kind {
        Kind::Error => 2,
        Kind::Warning => 1,
        _ => 0,
    }
}

fn notice_row(notice: &Feedback, columns: usize, tag: Option<&Line>) -> Line {
    let (subject, facts) = facts(notice);
    outcome_row(notice, subject, facts, columns, tag)
}

/// A result `✓`, warning `▲`, error `✕`, or a turn ending.
fn outcome_row(
    notice: &Feedback,
    subject: String,
    facts: Vec<Line>,
    columns: usize,
    tag: Option<&Line>,
) -> Line {
    let glyph = match (notice.ending, notice.kind) {
        (Some(Ending::Done), _) => Line::new(">_", GOOD.bold()),
        (Some(Ending::Stopped), _) => Line::new("■ ", WARNING),
        (Some(Ending::Failed), _) | (None, Kind::Error) => Line::new("✕ ", BAD.bold()),
        (None, Kind::Warning) => Line::new("▲ ", WARNING.bold()),
        (None, _) => Line::new("✓ ", GOOD.bold()),
    };
    let key = notice.action.map(|(key, label)| {
        let mut line = panel::keycap(key);
        line.push(&format!(" {label}"), DIM);
        line
    });
    fitted(glyph, Line::new(&subject, STRONG), facts, key, tag, columns)
}

/// `glyph label`; the glyph column is two cells, so labels line up across states.
fn headed(glyph: Line, label: Line) -> Line {
    let mut line = glyph;
    line.push(" ", BODY);
    line.append(label)
}

/// A static waiting state uses the same two-cell glyph and geometry as
/// the turn states. The optional command is an action hint, not a status fact.
fn waiting(label: &str, columns: usize, hint: Option<Line>, tag: Option<&Line>) -> Line {
    fitted(
        Line::new("? ", ACCENT.bold()),
        Line::new(label, STRONG),
        Vec::new(),
        hint,
        tag,
        columns,
    )
}

/// The label, then as many facts as fit before the key and Goal tag.
/// Facts yield first, then the tag, then the action key.
/// A long label yields room to the first fact down to half the row, so a
/// cause stays readable; a lone first fact is shortened rather than dropped
/// while it can be read.
fn fitted(
    glyph: Line,
    label: Line,
    facts: Vec<Line>,
    key: Option<Line>,
    tag: Option<&Line>,
    columns: usize,
) -> Line {
    let joined = |kept: &[Line]| {
        let mut line = Line::default();
        for (index, fact) in kept.iter().enumerate() {
            if index > 0 {
                line.push(" · ", DIM);
            }
            line = line.append(fact.clone());
        }
        line
    };
    let label_cells = panel::cells(&label);
    let key = key.as_ref();
    let candidates = [(key, tag), (key, None), (None, tag), (None, None)];
    for (key, tag) in candidates {
        let key_room = key.map_or(0, |key| panel::cells(key) + 2);
        let tag_room = tag.map_or(0, |tag| {
            panel::cells(tag) + if key.is_some() { 3 } else { 2 }
        });
        let room = columns.saturating_sub(2 + key_room + tag_room);
        let minimum = if key.is_some() && facts.is_empty() {
            label_cells
        } else {
            LABEL_MIN.min(label_cells)
        };
        if tag.is_some() && room < GLYPH_CHROME + minimum {
            continue;
        }
        let wanted = facts.first().map_or(0, |first| {
            GLYPH_CHROME + label_cells + 2 + panel::cells(first)
        });
        let cut = wanted.saturating_sub(room);
        let kept = label_cells.saturating_sub(cut).max(LABEL_MIN.max(room / 2));
        // A cut that neither lets the fact fit nor frees a readable span
        // only costs the label its last letters.
        let worth = kept + cut <= label_cells
            || label_cells.saturating_sub(kept) >= FACT_MIN
            || GLYPH_CHROME + label_cells > room;
        let mut row = if cut > 0 && worth {
            headed(glyph.clone(), label.shortened(kept))
        } else {
            headed(glyph.clone(), label.clone())
        };
        if tag.is_some() && panel::cells(&row) > room {
            row = headed(glyph.clone(), label.shortened(room - GLYPH_CHROME));
        }
        let used = panel::cells(&row);
        if key.is_some() && used > room {
            continue;
        }
        let space = room.saturating_sub(used + 2);
        let kept = (0..=facts.len())
            .rev()
            .find(|&count| count == 0 || panel::cells(&joined(&facts[..count])) <= space)
            .unwrap_or(0);
        if kept > 0 {
            row.push("  ", BODY);
            row = row.append(joined(&facts[..kept]));
        } else if let Some(first) = facts.first().filter(|_| space >= FACT_MIN) {
            row.push("  ", BODY);
            row = row.append(first.shortened(space));
        }
        let right = columns.saturating_sub(2);
        if let Some(key) = key {
            let end = right - tag.map_or(0, |tag| panel::cells(tag) + 3);
            row = with_trailing(row, key, end);
        }
        if let Some(tag) = tag {
            row = with_trailing(row, tag, right);
        }
        return row.shortened(columns);
    }
    headed(glyph, label).shortened(columns)
}

fn with_trailing(mut row: Line, trailing: &Line, end: usize) -> Line {
    let gap = end.saturating_sub(panel::cells(&row) + panel::cells(trailing));
    row.push(&" ".repeat(gap), BODY);
    row.append(trailing.clone())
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
    if !field("description").is_empty() {
        return text::clean(field("description"));
    }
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
    let host = |value: &str| {
        let rest = value.split_once("://").map_or(value, |(_, rest)| rest);
        short(rest.split(['/', '?', '#']).next().unwrap_or(rest))
    };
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
        "read" if arguments.get("paths").is_some() => {
            match arguments
                .get("paths")
                .and_then(Value::as_array)
                .unwrap_or(&[])
            {
                [path] => labelled(
                    "Reading",
                    short(
                        path.as_str()
                            .and_then(|path| path.rsplit(['/', '\\']).next())
                            .unwrap_or(""),
                    ),
                ),
                paths => format!("Reading {} files", paths.len()),
            }
        }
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
mod goal_tests;
#[cfg(test)]
mod tests;
