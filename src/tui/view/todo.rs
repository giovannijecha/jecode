//! Only the current plan; the count includes all non-cancelled tasks, even when filtered.
use super::panel::{self, Field, Part, Sheet, key};
use crate::{
    todo::{self, Phase, Task},
    tui::{
        line::Line,
        state::State,
        text,
        theme::{MUTED, SELECTED_SURFACE, STRONG, WARNING},
        todo::Panel,
    },
};

pub(in crate::tui) const NO_PLAN: &str = "No plan yet";

pub(in crate::tui) fn note(task: &Task, columns: usize) -> Vec<Line> {
    Line::new(&text::clean(&task.note), MUTED)
        .wrap(columns.saturating_sub(2).max(1), true)
        .into_iter()
        .map(|line| line.indent("  ", MUTED))
        .collect()
}

pub(super) fn sheet<'a>(state: &'a State, panel_state: &'a Panel, columns: usize) -> Sheet<'a> {
    let records = &state.collaboration;
    let plan = state.todo_plan.as_ref();
    let tasks = plan.map_or(&[][..], |p| p.tasks.as_slice());
    let filtered = plan.map_or_else(Vec::new, |p| panel_state.filtered(p, records));
    let total = filtered.len();
    let selected = panel_state.selected.min(total.saturating_sub(1));
    let current = filtered.get(selected).map(|&i| &tasks[i]);
    let expanded = current.is_some_and(|t| panel_state.expanded.as_deref() == Some(&t.id));
    let details = current
        .filter(|task| !task.note.is_empty() && (expanded || task.status == "blocked"))
        .map_or_else(Vec::new, |task| note(task, columns));
    let (value, caret) = panel_state
        .filter
        .viewport(columns.saturating_sub(1).max(1), false);
    let mut keys = vec![];
    if total > 1 {
        keys.push(key("↑↓", "move").optional());
    }
    if current.is_some_and(|t| !t.note.is_empty() && t.status != "blocked") {
        keys.push(key("Enter", if expanded { "fold" } else { "note" }));
    }
    keys.push(key("Esc", if expanded { "back" } else { "close" }));
    let done = tasks.iter().filter(|t| t.status == "done").count();
    let count = tasks.iter().filter(|t| t.status != "cancelled").count();
    Sheet {
        title: panel::title(None, "Todo", plan.map_or("", |p| &p.title)),
        aside: if tasks.is_empty() {
            Line::default()
        } else {
            Line::new(&format!("{done}/{count} done"), MUTED)
        },
        field: Some(Field {
            label: String::new(),
            value,
            caret,
            placeholder: "Filter tasks",
            suffix: "",
        }),
        draft_caret: false,
        head: vec![],
        total: Some(total + details.len()),
        body: Box::new(move |room| {
            if total == 0 {
                return vec![(
                    Line::new(
                        if tasks.is_empty() {
                            NO_PLAN
                        } else {
                            "No matches"
                        },
                        MUTED,
                    ),
                    Part::Keep,
                )];
            }
            let limit = room.saturating_sub(details.len()).max(1);
            let start = panel::start(selected, total, limit);
            let shown = filtered
                .iter()
                .enumerate()
                .skip(start)
                .take(limit)
                .map(|(at, &i)| {
                    let task = &tasks[i];
                    let on = at == selected;
                    let owner = todo::owner(task, records);
                    let phase = Phase::of(task, owner);
                    let word = if phase == Phase::NotStarted {
                        "pending"
                    } else {
                        phase.word(columns < 64)
                    };
                    let mut facts = Line::default();
                    if let Some(name) = todo::owner_label(task, owner) {
                        facts.push(&format!("{name} · "), MUTED);
                    }
                    facts.push(
                        word,
                        if phase == Phase::Blocked {
                            WARNING
                        } else {
                            MUTED
                        },
                    );
                    let name = Line::new(
                        &text::clean(&task.title),
                        if on { STRONG.bold() } else { STRONG },
                    );
                    let row = panel::spread(name, facts, columns.saturating_sub(1), None);
                    (row, on.then_some(SELECTED_SURFACE))
                })
                .collect();
            let mut rows: Vec<_> = panel::window(shown, start, total, limit, columns)
                .into_iter()
                .enumerate()
                .map(|(index, row)| {
                    let distance = (index + start).abs_diff(selected);
                    (
                        row,
                        if distance == 0 {
                            Part::Keep
                        } else {
                            Part::Row(distance)
                        },
                    )
                })
                .collect();
            let visible = room.saturating_sub(rows.len());
            let offset = panel_state
                .offset
                .min(details.len().saturating_sub(visible));
            rows.extend(
                details
                    .iter()
                    .skip(offset)
                    .take(visible)
                    .cloned()
                    .map(|line| (line, Part::Keep)),
            );
            rows
        }),
        tail: Box::new(move |overflow| panel::keys(&keys, columns, overflow)),
        confirming: false,
    }
}
