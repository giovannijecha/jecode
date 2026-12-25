//! A single dock, shared by draft, completion, filters, questions and guards.
use super::{
    Interaction, agents, ask, footer, information, menus,
    panel::{self, Part, Sheet},
    processes, status, todo,
};
mod editor;
mod field;
use crate::tui::{
    line::Line,
    state::State,
    text,
    theme::{HAIRLINE, MUTED, STRONG, Style},
};

type Dock = (Vec<Line>, Option<(usize, usize)>);

pub(super) fn render(
    state: &State,
    model: &str,
    directory: &str,
    columns: usize,
    height: usize,
) -> Dock {
    let owner = state.interaction();
    let mut facts = footer::rows(state, model, directory, columns);
    // Below the normal layout budget the caret and confirmation take priority.
    if height < facts.len() + if owner == Interaction::Compose { 3 } else { 6 } {
        facts.clear();
    }
    let alert = if panel_alert(state, height) {
        status::notice(state, columns)
    } else {
        None
    };
    let room = height.saturating_sub(facts.len() + usize::from(alert.is_some()));
    let (mut lines, cursor) = match owner {
        Interaction::Question => {
            let (request, ask) = state
                .question
                .as_ref()
                .zip(state.ask_panel.as_ref())
                .expect("question owner");
            ask::block(request, ask, columns, room)
        }
        Interaction::Compose => draft(state, columns, room),
        _ => {
            let sheet = sheet(state, columns).expect("panel owner");
            docked(state, &sheet, columns, room)
        }
    };
    let cursor = if let Some(alert) = alert {
        lines.insert(0, alert);
        cursor.map(|(r, c)| (r + 1, c))
    } else {
        cursor
    };
    lines.extend(facts);
    (lines, cursor)
}

fn sheet(state: &State, columns: usize) -> Option<Sheet<'_>> {
    match state.interaction() {
        Interaction::Quit => Some(super::quit::sheet(state, state.quitting.as_ref()?, columns)),
        Interaction::Processes => Some(processes::sheet(state.processes.as_ref()?, columns)),
        Interaction::Agents => Some(agents::sheet(state, state.agents_panel.as_ref()?, columns)),
        Interaction::Todo => Some(todo::sheet(state, state.todo_panel.as_ref()?, columns)),
        Interaction::Information => Some(information::sheet(state.information.as_ref()?, columns)),
        Interaction::Selector => Some(menus::sheet(state.selector.as_ref()?, columns)),
        Interaction::Completion => Some(super::commands::sheet(state, columns)),
        Interaction::Question | Interaction::Compose => None,
    }
}

struct Rows {
    parts: Vec<(Line, Part)>,
    caret: Option<(usize, usize)>,
}

/// The same measurement drives navigation and display. The menu never borrows
/// the draft, except for slash completion where the draft *is* the filter.
fn measured(state: &State, sheet: &Sheet, columns: usize, height: usize) -> (Rows, usize) {
    let limit = window(state).min(height.saturating_sub(6).max(1));
    let mut field = Vec::new();
    let mut cursor = None;
    if sheet.draft_caret {
        let input = editor::input(state, columns, STRONG, limit, true);
        cursor = Some(input.cursor);
        field = input.lines;
    } else if let Some(filter) = &sheet.field {
        let (lines, at) = field::rows(filter, columns, limit);
        field = lines;
        cursor = Some(at);
    }
    let field_height = field.len() + usize::from(!field.is_empty());
    let fixed = 1 + sheet.head.len() + field_height + (sheet.tail)(true).len();
    let mut capacity = panel::room(state.height, height, fixed);
    loop {
        let mut parts = vec![(
            rule(columns, HAIRLINE, &sheet.title, &sheet.aside),
            Part::Keep,
        )];
        parts.extend(sheet.head.iter().cloned().map(|line| (line, Part::Header)));
        let first = parts.len();
        parts.extend((sheet.body)(capacity));
        let body = first..parts.len();
        if !field.is_empty() {
            parts.push((rule(columns, HAIRLINE, &[], &Line::default()), Part::Chrome));
        }
        let caret = cursor.map(|(row, col)| (parts.len() + row, col));
        parts.extend(field.iter().cloned().map(|line| (line, Part::Draft)));
        let keys = (sheet.tail)(sheet.total.is_none_or(|total| total > capacity));
        let last = keys.len().saturating_sub(1);
        for (i, key) in keys.into_iter().enumerate() {
            let part = if sheet.confirming {
                Part::Focus
            } else if i == last {
                Part::Keep
            } else {
                Part::Row(0)
            };
            let line = if i == last && panel::cells(&key) + 5 <= columns {
                rule(columns, HAIRLINE, &[], &key)
            } else {
                key.shortened(columns)
            };
            parts.push((line, part));
        }
        let visible = panel::kept_indices(&parts, caret, height)
            .into_iter()
            .filter(|i| body.contains(i))
            .count()
            .min(capacity);
        if visible == 0 || visible >= capacity {
            return (Rows { parts, caret }, visible);
        }
        capacity = visible;
    }
}

fn panel_alert(state: &State, height: usize) -> bool {
    !matches!(
        state.interaction(),
        Interaction::Compose | Interaction::Question | Interaction::Quit
    ) && height >= 7
        && state.notice.iter().chain(&state.copy_notice).any(|n| {
            !n.in_progress()
                && matches!(
                    n.kind,
                    crate::tui::state::Kind::Error | crate::tui::state::Kind::Warning
                )
        })
}

/// Navigation uses the same footer and alert budget as paint.
pub(super) fn panel_height(state: &State, height: usize) -> usize {
    let footer = footer::height(state.width);
    let room = if height >= 6 + footer {
        height - footer
    } else {
        height
    };
    room.saturating_sub(usize::from(panel_alert(state, height)))
}

pub(super) fn panel_room(state: &State) -> usize {
    panel_dimensions(state).1
}
pub(super) fn panel_dimensions(state: &State) -> (usize, usize) {
    let columns = state.width.max(1);
    sheet(state, columns).map_or((0, 0), |sheet| {
        let height = super::chrome_height(state).min(state.height);
        let room = panel_height(state, height);
        let visible = measured(state, &sheet, columns, room).1;
        (sheet.total.unwrap_or(visible), visible)
    })
}
fn docked(state: &State, sheet: &Sheet, columns: usize, height: usize) -> Dock {
    let (rows, _) = measured(state, sheet, columns, height);
    panel::fitted(rows.parts, rows.caret, height)
}
#[cfg(test)]
pub(super) fn panel_rows(sheet: &Sheet, columns: usize, height: usize) -> Vec<Line> {
    let state = State {
        width: columns,
        height,
        ..State::default()
    };
    docked(&state, sheet, columns, height).0
}

fn window(state: &State) -> usize {
    (state.height / 3).clamp(5, 10)
}

fn draft(state: &State, columns: usize, height: usize) -> Dock {
    let mut parts = Vec::new();
    let notice = status::notice(state, columns);
    let mut upper = Vec::new();
    let mut lower = Vec::new();
    let mut hint = Line::default();
    if let Some((message, paused)) = state.queue.pending() {
        let name = if paused { "Paused" } else { "Queued" };
        if state.editor.text.is_empty() {
            hint = Line::new("↑ edit", MUTED);
        }
        let room = columns.saturating_sub(panel::cells(&hint) + 8);
        let first = text::clean(message.lines().next().unwrap_or(""));
        upper.push(Line::new(
            &text::ellipsize(&format!("{name} · {first}"), room),
            MUTED,
        ));
        if let Some(line) = notice {
            lower.push(line);
        }
    } else if let Some(line) = notice {
        upper.push(line);
    }
    let live = status::row(state, columns, true);
    if !live.spans.is_empty() {
        parts.push((live, Part::Keep));
    }
    for label in [&mut upper, &mut lower] {
        if label
            .first()
            .is_some_and(|line| panel::cells(line) + 5 > columns)
        {
            parts.push((label.remove(0).shortened(columns), Part::Keep));
        }
    }
    let limit = height.saturating_sub(parts.len() + 2);
    let input = editor::input(state, columns, STRONG, limit, true);
    if hint.spans.is_empty() {
        hint = Line::new(&input.position, MUTED);
    }
    parts.push((rule(columns, HAIRLINE, &upper, &hint), Part::Chrome));
    let cursor = Some((parts.len() + input.cursor.0, input.cursor.1));
    parts.extend(input.lines.into_iter().map(|line| (line, Part::Draft)));
    parts.push((
        rule(columns, HAIRLINE, &lower, &Line::default()),
        Part::Chrome,
    ));
    panel::fitted(parts, cursor, height)
}

/// A full-width rule with an optional `─ label` and an aside before ` ─` on
/// the right; the aside drops first, then the label shortens.
pub(super) fn rule(columns: usize, style: Style, label: &[Line], aside: &Line) -> Line {
    let tail = |aside: &Line| {
        if aside.spans.is_empty() {
            Line::default()
        } else {
            let mut line = Line::new(" ", style);
            line = line.append(aside.clone());
            line.push(" ─", style);
            line
        }
    };
    let head = |label: &Line| {
        let mut line = Line::new("─ ", style);
        line = line.append(label.clone());
        line.push(" ", style);
        line
    };
    let fits = |head: &Line, tail: &Line| panel::cells(head) + panel::cells(tail) + 2 <= columns;
    let finish = |head: Line, tail: Line| {
        let fill = columns.saturating_sub(panel::cells(&head) + panel::cells(&tail));
        let mut line = head;
        line.push(&"─".repeat(fill), style);
        line.append(tail).shortened(columns)
    };
    if label.is_empty() {
        let tail = tail(aside);
        return if fits(&Line::default(), &tail) {
            finish(Line::default(), tail)
        } else {
            Line::new(&"─".repeat(columns), style)
        };
    }
    // The aside drops before the label loses detail.
    for head in label.iter().map(head) {
        for tail in [tail(aside), Line::default()] {
            if fits(&head, &tail) {
                return finish(head, tail);
            }
        }
    }
    let last = label.last().unwrap();
    let room = columns.saturating_sub(5);
    if room < 3 {
        return Line::new(&"─".repeat(columns), style);
    }
    finish(head(&last.shortened(room)), Line::default())
}
