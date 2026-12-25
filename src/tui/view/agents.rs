//! Open assignments. Viewing a report never marks it reviewed.
use super::panel::{self, Field, Part, Sheet, key};
use crate::{
    json::Value,
    tui::{
        agents::{self, Panel, value},
        line::Line,
        state::State,
        text,
        theme::{MUTED, SELECTED_SURFACE, STRONG, WARNING},
    },
};

pub(in crate::tui) fn report(record: &Value, columns: usize) -> Vec<Line> {
    let width = columns.saturating_sub(2).max(1);
    Line::new(&text::clean(agents::detail(record)), MUTED)
        .wrap(width, true)
        .into_iter()
        .map(|line| line.indent("  ", MUTED))
        .collect()
}

pub(super) fn sheet<'a>(state: &'a State, panel_state: &'a Panel, columns: usize) -> Sheet<'a> {
    let records = &state.collaboration;
    let filtered = panel_state.filtered(records);
    let total = filtered.len();
    let open = records
        .iter()
        .filter(|r| r.get("closed") != Some(&Value::Bool(true)))
        .count();
    let selected = panel_state.selected.min(total.saturating_sub(1));
    let current = filtered.get(selected).map(|&i| &records[i]);
    let expanded =
        current.filter(|record| panel_state.expanded.as_deref() == Some(value(record, "id")));
    let details = expanded.map_or_else(Vec::new, |r| report(r, columns));
    let (value_text, caret) = panel_state
        .filter
        .viewport(columns.saturating_sub(1).max(1), false);
    let mut keys = vec![];
    if let Some(record) = current {
        keys.push(key("↑↓", if expanded.is_some() { "scroll" } else { "move" }).optional());
        keys.push(key(
            "Enter",
            if expanded.is_some() {
                "fold"
            } else if value(record, "state") == "returned" {
                "result"
            } else {
                "reason"
            },
        ));
    }
    keys.push(key(
        "Esc",
        if expanded.is_some() { "back" } else { "close" },
    ));
    Sheet {
        title: panel::title(None, "Agents", ""),
        aside: Line::new(&format!("{open} open"), MUTED),
        field: Some(Field {
            label: String::new(),
            value: value_text,
            caret,
            placeholder: "Find an agent",
            suffix: "",
        }),
        draft_caret: false,
        head: vec![],
        total: Some(total + details.len()),
        body: Box::new(move |room| {
            if total == 0 {
                return vec![(
                    Line::new(
                        if open == 0 {
                            "No open assignments"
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
                    let record = &records[i];
                    let on = at == selected;
                    let mut name = Line::new(
                        &agents::label(record),
                        if on { STRONG.bold() } else { STRONG },
                    );
                    name.push(
                        &format!(
                            "  {}",
                            text::clean(value(record, "title")).replace('\n', " ")
                        ),
                        MUTED,
                    );
                    let status = agents::status(record);
                    let state = if columns < 64 {
                        status.trim_end_matches(" · main review")
                    } else {
                        status
                    };
                    let tone = if state == "outcome unknown" {
                        WARNING
                    } else {
                        MUTED
                    };
                    let row = panel::spread(
                        name,
                        Line::new(state, tone),
                        columns.saturating_sub(1),
                        None,
                    );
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
            let page = room.saturating_sub(rows.len());
            let offset = panel_state.offset.min(details.len().saturating_sub(page));
            rows.extend(
                details
                    .iter()
                    .skip(offset)
                    .take(page)
                    .cloned()
                    .map(|line| (line, Part::Keep)),
            );
            rows
        }),
        tail: Box::new(move |overflow| panel::keys(&keys, columns, overflow)),
        confirming: false,
    }
}
