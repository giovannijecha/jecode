//! Goal's inspection sheet and two-choice confirmation, on the ordinary dock.

use super::{
    composer,
    panel::{self, Part, Sheet, key},
};
use crate::{
    goal::{Goal, Status},
    tui::{
        goals::Confirmation,
        line::Line,
        text,
        theme::{ACCENT, BAD, BODY, DIM, GOOD, HAIRLINE, MUTED, STRONG, Style, WARNING},
    },
};

pub(super) fn ink(status: Status) -> Style {
    match status {
        Status::Active => ACCENT,
        Status::Paused => WARNING,
        Status::Blocked => BAD,
        Status::Completed => GOOD,
    }
}

/// The same label grid for both sheets. Below 18 cells of value space,
/// the label gets its own row and the value is indented below it.
struct Pairs {
    width: usize,
    indent: usize,
    stacked: bool,
}

impl Pairs {
    fn new(width: usize, labels: &[&str]) -> Self {
        let column = labels
            .iter()
            .map(|name| text::cells(name))
            .max()
            .unwrap_or(0)
            + 2;
        let stacked = width.saturating_sub(column) < 18;
        Self {
            width,
            indent: if stacked {
                2.min(width.saturating_sub(1))
            } else {
                column
            },
            stacked,
        }
    }

    fn width(&self) -> usize {
        self.width.saturating_sub(self.indent).max(1)
    }

    fn value(&self, label: &str, value: &Line) -> Vec<Line> {
        self.rows(label, value.wrap(self.width(), true))
    }

    fn rows(&self, label: &str, value: Vec<Line>) -> Vec<Line> {
        let label = Line::new(label, MUTED);
        let indent = " ".repeat(self.indent);
        let mut rows = Vec::new();
        if self.stacked {
            rows.push(label.shortened(self.width));
        }
        rows.extend(value.into_iter().enumerate().map(|(index, line)| {
            if index == 0 && !self.stacked {
                panel::fit(label.clone(), self.indent, None).append(line)
            } else {
                line.indent(&indent, MUTED)
            }
        }));
        rows
    }
}

pub(super) fn sheet(goal: Option<&Goal>, offset: usize, columns: usize) -> Sheet<'_> {
    let width = panel::text_width(columns);
    let rows = inspection(goal, width);
    let total = rows.len();
    Sheet {
        title: panel::title(None, "Goal", ""),
        aside: Line::default(),
        field: None,
        draft_caret: false,
        head: vec![],
        body: Box::new(move |room| {
            let start = offset.min(total.saturating_sub(room));
            let shown = rows
                .iter()
                .skip(start)
                .take(room)
                .map(|row| (panel::indent(row.clone(), columns), None))
                .collect();
            panel::window(shown, start, total, room, columns)
                .into_iter()
                .enumerate()
                .map(|(index, row)| (row, Part::Row(index)))
                .collect()
        }),
        total: Some(total),
        tail: Box::new(move |overflow| {
            panel::keys(
                &[key("↑↓", "scroll").scrolling(), key("Esc", "close")],
                width,
                overflow,
            )
        }),
        confirming: false,
    }
}

pub(super) fn inspection(goal: Option<&Goal>, width: usize) -> Vec<Line> {
    let Some(goal) = goal else {
        return Line::new(
            "No goal in this conversation. /goal <text> sets one and starts it.",
            DIM,
        )
        .wrap(width, true);
    };
    let label = match goal.status {
        Status::Active => "Latest",
        Status::Paused | Status::Blocked => "Reason",
        Status::Completed => "Outcome",
    };
    let pairs = Pairs::new(width, &["State", label, "Commands"]);
    let mut rows = Line::new(&text::clean(&goal.objective), STRONG).wrap(width, true);
    rows.push(Line::default());
    let mut state = Line::new(goal.status.label(), ink(goal.status));
    if goal.status == Status::Active {
        let minutes = goal.started / 60_000;
        state.push(
            &format!(
                " · turn {} · since {:02}:{:02} UTC",
                goal.turns,
                (minutes / 60) % 24,
                minutes % 60
            ),
            DIM,
        );
    } else if goal.turns > 0 {
        state.push(&format!(" · turn {}", goal.turns), DIM);
    }
    rows.extend(pairs.value("State", &state));
    if let Some(detail) = &goal.detail {
        rows.extend(pairs.value(label, &Line::new(&text::clean(detail), BODY)));
    }
    let mut commands = match goal.status {
        Status::Active => vec!["/goal pause"],
        Status::Paused | Status::Blocked => vec!["/goal resume"],
        Status::Completed => vec![],
    };
    commands.extend(["/goal <text>", "/goal clear"]);
    let mut keys = Vec::new();
    let mut row = Line::default();
    for command in commands {
        if !row.spans.is_empty() {
            if panel::cells(&row) + 3 + text::cells(command) <= pairs.width() {
                row.push("   ", MUTED);
            } else {
                keys.push(std::mem::take(&mut row));
            }
        }
        row = row.append(panel::keycap(command));
    }
    keys.push(row);
    let keys = keys
        .into_iter()
        .flat_map(|row| row.wrap(pairs.width(), false))
        .collect();
    rows.extend(pairs.rows("Commands", keys));
    rows
}

pub(super) fn confirmation(
    shown: &Confirmation,
    status: Line,
    columns: usize,
    height: usize,
) -> Vec<Line> {
    let title = panel::title(
        None,
        "Replace goal",
        if shown.is_model() {
            "from the model"
        } else {
            ""
        },
    );
    let layout = Layout::new(shown, columns, height);
    let mut parts = vec![
        (status, Part::Chrome),
        (
            composer::rule(columns, HAIRLINE, &title, &Line::default()),
            Part::Keep,
        ),
    ];
    let window = layout.window;
    for row in layout.rows.into_iter().skip(window.start).take(window.room) {
        parts.push((panel::indent(row, columns), Part::Keep));
    }
    parts.push((Line::default(), Part::Space));
    for (row, _) in layout.choices {
        parts.push((row, Part::Focus));
    }
    parts.push((Line::default(), Part::Space));
    for row in layout.keys {
        parts.push((panel::indent(row, columns), Part::Focus));
    }
    panel::fitted(parts, None, height).0
}

/// The two choices, escape, and two comparison rows (enough for a stacked
/// label) outrank the usual two-thirds limit.
pub(super) fn floor(shown: &Confirmation, columns: usize) -> usize {
    3 + choices(shown, columns).len() + keys(shown, columns, Some(9999)).len()
}

#[derive(Clone, Copy)]
pub(in crate::tui) struct Window {
    pub start: usize,
    pub room: usize,
    pub end: usize,
}

pub(super) fn window(shown: &Confirmation, columns: usize, height: usize) -> Window {
    Layout::new(shown, columns, height).window
}

struct Layout {
    rows: Vec<Line>,
    keys: Vec<Line>,
    choices: Vec<(Line, bool)>,
    window: Window,
}

impl Layout {
    fn new(shown: &Confirmation, columns: usize, height: usize) -> Self {
        let pairs = Pairs::new(
            panel::text_width(columns),
            &["Current", "Proposed", "Reason"],
        );
        let mut rows = pairs.value("Current", &shown.current);
        let proposed = rows.len();
        rows.extend(pairs.value("Proposed", &shown.proposed));
        if let Some(reason) = &shown.reason {
            rows.extend(pairs.value("Reason", &Line::new(&text::clean(reason), MUTED)));
        }
        let choices = choices(shown, columns);
        let mut tail = keys(shown, columns, None);
        let fixed = 1 + choices.len(); // The title and both choices always stay.
        let fits = rows.len() + fixed + tail.len() < height; // Leave the status row when all text fits.
        let mut window = Window {
            start: 0,
            room: rows.len(),
            end: 0,
        };
        if !fits {
            // Measure with the largest hidden count (it may wrap to one more row).
            window.room = height
                .saturating_sub(fixed + keys(shown, columns, Some(rows.len())).len())
                .min(rows.len().saturating_sub(1))
                .max(1);
            window.end = rows.len().saturating_sub(window.room).max(proposed);
            // Open with Proposed itself, even when it is shorter than the window.
            window.start = shown.scroll.unwrap_or(proposed).min(window.end);
            let hidden = rows.len() - window.room.min(rows.len() - window.start);
            tail = keys(shown, columns, Some(hidden));
        }
        Self {
            rows,
            keys: tail,
            choices,
            window,
        }
    }
}

fn choices(shown: &Confirmation, columns: usize) -> Vec<(Line, bool)> {
    let replace = match shown.status {
        Status::Active => "Save it; work continues toward it",
        Status::Paused => "Save it; the Goal stays paused",
        Status::Blocked | Status::Completed => "Save it as paused; /goal resume starts it",
    };
    let keep = if shown.is_model() {
        "Nothing changes; the model is told"
    } else {
        "Nothing changes"
    };
    panel::choices_with_facts(
        &[("Replace", replace), ("Keep current", keep)],
        shown.focus,
        columns,
    )
}

fn keys(shown: &Confirmation, columns: usize, hidden: Option<usize>) -> Vec<Line> {
    let label = hidden.map(|n| format!("+{n} {}", if n == 1 { "line" } else { "lines" }));
    let choose = if shown.focus.is_some() {
        "Enter"
    } else {
        "1–2"
    };
    let mut list = vec![key(choose, "choose"), key("↑↓", "move")];
    if let Some(label) = &label {
        list.push(key("PgUp/PgDn", label));
    }
    list.push(key("Esc", if shown.is_model() { "close" } else { "back" }));
    panel::keys(&list, panel::text_width(columns), false)
}
