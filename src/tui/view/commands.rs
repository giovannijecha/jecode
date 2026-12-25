//! The commands, in their two forms. `/` completion: the draft is the filter, and the
//! composer stays. `Ctrl+G`: a sheet with its own filter, and the draft waits above it.
//! Both routes render the same rows; only completion can queue a busy command.

use super::{
    menus::highlighted,
    panel::{self, Key, Part, Sheet, key},
};
use crate::{
    session::commands::COMMANDS,
    tui::{
        line::Line,
        selector::Selector,
        state::State,
        text,
        theme::{DIM, MUTED, STRONG},
    },
};

pub(super) fn sheet(state: &State, columns: usize) -> Sheet<'_> {
    let width = panel::text_width(columns);
    Sheet {
        title: panel::title(None, "Commands", ""),
        aside: Line::new(&aside(state), MUTED),
        field: None,
        draft_caret: true,
        head: Vec::new(),
        body: Box::new(move |room| body(state, columns, room)),
        total: None,
        tail: Box::new(move |_| ending(state, width)),
        confirming: false,
    }
}

fn aside(state: &State) -> String {
    let menu = &state.suggestions;
    if !menu.visible {
        String::new()
    } else if state.editor.text == "/" {
        format!("{} commands", COMMANDS.len())
    } else if menu.matches.len() == 1 {
        "1 match".into()
    } else {
        format!("{} matches", menu.matches.len())
    }
}

/// The command named by a draft that already carries arguments.
fn typed(state: &State) -> Option<&'static crate::session::commands::Command> {
    let name = state.editor.text.split_whitespace().next()?;
    COMMANDS
        .iter()
        .find(|command| command.name.eq_ignore_ascii_case(name))
}

fn ending(state: &State, width: usize) -> Vec<Line> {
    let menu = &state.suggestions;
    let immediate = if menu.visible {
        menu.chosen()
    } else {
        state.editor.text.split_whitespace().next()
    }
    .is_some_and(|name| crate::tui::commands::immediate(name) || crate::tui::commands::menu(name));
    let action = if state.activity.is_some() && !immediate {
        "queue"
    } else {
        "run"
    };
    let mut keys: Vec<Key> = Vec::new();
    if menu.visible && !menu.matches.is_empty() {
        keys.extend([
            key("↑↓", "move").optional(),
            key("Tab", "complete").optional(),
        ]);
    }
    keys.extend([key("Enter", action), key("Esc", "close")]);
    panel::keys(&keys, width, true)
}

fn body(state: &State, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let menu = &state.suggestions;
    if !menu.visible {
        // A command with arguments keeps its description below the composer.
        return typed(state)
            .map(|command| {
                let line = Line::new(&text::clean(command.description(true)), MUTED);
                (panel::indent(line, columns), Part::Keep)
            })
            .into_iter()
            .collect();
    }
    listed(
        menu.matches.len(),
        Some(menu.selected),
        room,
        columns,
        |position| {
            let hit = &menu.matches[position];
            (hit.index, &hit.positions, false)
        },
    )
}

pub(super) fn palette(menu: &Selector, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let selected = menu.selectable(menu.selected).then_some(menu.selected);
    listed(menu.filtered.len(), selected, room, columns, |position| {
        let hit = &menu.filtered[position];
        (hit.index, &hit.name, !menu.selectable(position))
    })
}

fn listed<'a>(
    total: usize,
    selected: Option<usize>,
    room: usize,
    columns: usize,
    item: impl Fn(usize) -> (usize, &'a [usize], bool),
) -> Vec<(Line, Part)> {
    if total == 0 {
        return vec![(
            panel::indent(Line::new("No matching command", MUTED), columns),
            Part::Keep,
        )];
    }
    let focus = selected.unwrap_or(0);
    let start = panel::start(focus, total, room);
    let names = COMMANDS
        .iter()
        .map(|command| text::cells(command.name))
        .max()
        .unwrap_or(0)
        + 2;
    let end = columns.saturating_sub(2);
    let shown = (start..total)
        .take(room)
        .map(|position| {
            let on = selected == Some(position);
            let (index, matched, later) = item(position);
            let command = &COMMANDS[index];
            let mut line = Line::default();
            let style = if later {
                DIM
            } else if on {
                STRONG.bold()
            } else {
                STRONG
            };
            highlighted(
                &mut line,
                command.name,
                if later || on {
                    &[]
                } else {
                    matched.strip_prefix(&[0]).unwrap_or(matched)
                },
                style,
            );
            if end > names {
                line = panel::fit(line, names, None);
                let description = if later {
                    "after this turn"
                } else {
                    command.description
                };
                line.push(
                    &text::ellipsize(description, end - names),
                    if later { DIM } else { MUTED },
                );
            }
            panel::choice(line, on, columns)
        })
        .collect();
    panel::window(shown, start, total, room, columns)
        .into_iter()
        .enumerate()
        .map(|(offset, line)| {
            let distance = (start + offset).abs_diff(focus);
            (
                line,
                if distance == 0 {
                    Part::Keep
                } else {
                    Part::Row(distance)
                },
            )
        })
        .collect()
}
