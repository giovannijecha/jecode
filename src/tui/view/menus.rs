use super::{
    commands,
    panel::{self, Field, Key, Part, Sheet, key},
};
use crate::tui::{
    line::Line,
    motion,
    selector::{Badge, Choice, Hit, Purpose, Selector},
    text,
    theme::{ACCENT, BAD, MUTED, STRONG, Style},
};

pub(super) fn sheet(menu: &Selector, columns: usize) -> Sheet<'_> {
    let width = if matches!(menu.purpose, Purpose::Loading) {
        columns
    } else {
        panel::text_width(columns)
    };
    let working = matches!(menu.purpose, Purpose::Sessions { working: true, .. });
    let title = if working {
        "Deleting conversation…"
    } else {
        &menu.title
    };
    let body: panel::Body = match menu.purpose {
        // Align with the composer. Wrap rather than truncate.
        Purpose::Loading => Box::new(move |_| {
            motion::shimmer(&menu.message, motion::frame(), false)
                .into_wrapped(columns, true)
                // Keep the first line, but don't crowd out Esc with continuation rows.
                .enumerate()
                .map(|(i, row)| (row, if i == 0 { Part::Keep } else { Part::Row(i) }))
                .collect()
        }),
        Purpose::Commands { .. } => Box::new(move |room| commands::palette(menu, columns, room)),
        _ => Box::new(move |room| list(menu, columns, room)),
    };
    Sheet {
        title: panel::title(menu.parent, title, &menu.context),
        aside: aside(menu),
        field: field_render(menu),
        draft_caret: false,
        body,
        tail: ending(menu, width),
        confirming: menu.delete_target().is_some(),
    }
}

fn noun(menu: &Selector) -> String {
    match &menu.purpose {
        Purpose::Models => "models".into(),
        Purpose::Providers => "providers".into(),
        Purpose::Sessions { .. } => "conversations".into(),
        _ => menu.title.to_lowercase(),
    }
}

fn aside(menu: &Selector) -> Line {
    let count = |noun: &str| {
        let total = menu.options.len();
        let all = text::counted(total, noun);
        if menu.filtered.len() < total {
            format!("{} of {all}", menu.filtered.len())
        } else {
            all
        }
    };
    let text = match &menu.purpose {
        Purpose::Commands { .. } => count("command"),
        Purpose::Models => count("model"),
        Purpose::Providers => count("provider"),
        Purpose::Sessions { .. } if !menu.options.is_empty() => count("conversation"),
        Purpose::Mode { default } => format!("new conversations use {}", default.name()),
        _ => String::new(),
    };
    Line::new(&text, MUTED)
}

/// The key row, or the confirmation that replaces it.
fn ending(menu: &Selector, width: usize) -> Vec<Line> {
    let back = if menu.parent.is_some() {
        "back"
    } else {
        "close"
    };
    let close = [key("Esc", back)];
    let deleting = menu.delete_target().is_some();
    let keys: Vec<Key> = match &menu.purpose {
        Purpose::Sessions { working: true, .. } => vec![key("Ctrl+Q", "quit after cleanup")],
        Purpose::Sessions { .. } if deleting => {
            return panel::confirm(
                "Delete conversation and files, stop processes?",
                &[key("Enter", "delete"), key("Esc", "cancel")],
                width,
            );
        }
        Purpose::Sessions { .. } if menu.options.is_empty() => close.to_vec(),
        Purpose::Sessions { .. } => vec![
            key("↑↓", "move").optional(),
            key("Enter", "resume"),
            key("Ctrl+D", "delete"),
            close[0],
        ],
        Purpose::Loading if width < "Esc ".len() + back.len() => {
            return vec![panel::keycap("Esc").shortened(width)];
        }
        Purpose::Loading => close.to_vec(),
        Purpose::Models => vec![
            key("↑↓", "move").optional(),
            key("Tab", "provider"),
            key("Enter", "choose"),
            close[0],
        ],
        Purpose::Commands { .. } if menu.chosen().is_some() => {
            vec![key("↑↓", "move").optional(), key("Enter", "run"), close[0]]
        }
        Purpose::Commands { .. } => close.to_vec(),
        Purpose::Copy => vec![key("↑↓", "move").optional(), key("Enter", "copy"), close[0]],
        _ => vec![
            key("↑↓", "move").optional(),
            key("Enter", "choose"),
            close[0],
        ],
    };
    panel::keys(&keys, width)
}

fn list(menu: &Selector, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let empty = if menu.options.is_empty() && matches!(menu.purpose, Purpose::Sessions { .. }) {
        Some(("No saved conversations", MUTED))
    } else if menu.filtered.is_empty() {
        Some(("No matching option", MUTED))
    } else {
        None
    };
    if let Some((empty, style)) = empty {
        return Line::new(empty, style)
            .wrap(panel::text_width(columns), true)
            .into_iter()
            .map(|row| (panel::indent(row, columns), Part::Keep))
            .collect();
    }
    let total = menu.filtered.len();
    let start = panel::start(menu.selected, total, room);
    let names = name_width(menu, panel::text_width(columns));
    let shown: Vec<_> = menu
        .filtered
        .iter()
        .enumerate()
        .skip(start)
        .take(room)
        .map(|(index, hit)| {
            let on = index == menu.selected;
            panel::choice(option(menu, hit, on, names, columns), on, columns)
        })
        .collect();
    panel::window(shown, start, total, room, columns)
        .into_iter()
        .enumerate()
        .map(|(offset, line)| {
            let index = start + offset;
            let part = if index == menu.selected {
                Part::Keep
            } else {
                Part::Row(index.abs_diff(menu.selected))
            };
            (line, part)
        })
        .collect()
}

/// The fact column: the widest name, plus two, at most 3/5 of the text width.
fn name_width(menu: &Selector, width: usize) -> usize {
    let widest = menu
        .options
        .iter()
        .map(|option| text::cells(&text::clean(&option.name)))
        .max();
    widest.map_or(0, |widest| (widest + 2).min(width * 3 / 5))
}

/// `text` with the characters at `matched` in bold accent.
pub(super) fn highlighted(line: &mut Line, value: &str, matched: &[usize], style: Style) {
    highlighted_shifted(line, value, matched, 0, style);
}

fn highlighted_shifted(
    line: &mut Line,
    value: &str,
    matched: &[usize],
    dropped: usize,
    style: Style,
) {
    for (position, character) in value.chars().enumerate() {
        let source =
            (position > 0 || dropped == 0).then(|| position + dropped - usize::from(dropped > 0));
        line.push(
            &character.to_string(),
            if source.is_some_and(|source| matched.contains(&source)) {
                ACCENT.bold()
            } else {
                style
            },
        );
    }
}

fn start_ellipsized(value: &str, room: usize) -> (String, usize) {
    let shown = text::ellipsize_start(value, room);
    let dropped = if shown == value {
        0
    } else {
        value.chars().count() + 1 - shown.chars().count()
    };
    (shown, dropped)
}

/// Left-aligned name, optional fact and right-aligned status.
fn option(menu: &Selector, hit: &Hit, on: bool, names: usize, columns: usize) -> Line {
    let value = &menu.options[hit.index];
    let deleting = menu.delete_target() == Some(hit.index);
    let end = columns.saturating_sub(2);
    let mut line = Line::default();
    let style = if deleting {
        BAD.bold()
    } else if on {
        STRONG.bold()
    } else {
        STRONG
    };
    // The badge leaves before the last few cells of the name.
    let min_name = if matches!(menu.purpose, Purpose::Sessions { .. }) {
        text::cells(&value.name)
    } else {
        4
    };
    let right = Some(badge(value.badge.as_ref()))
        .filter(|right| end >= min_name + 2 + panel::cells(right))
        .unwrap_or_default();
    let badge = panel::cells(&right);
    let room = end.saturating_sub(badge + if badge > 0 { 2 } else { 0 });
    let clean_name = text::clean(&value.name);
    let (name, dropped) = if matches!(value.choice, Choice::Model(_)) {
        start_ellipsized(&clean_name, room)
    } else {
        (text::ellipsize(&clean_name, room), 0)
    };
    highlighted_shifted(
        &mut line,
        &name,
        if on { &[] } else { &hit.name },
        dropped,
        style,
    );
    let column = names.max(text::cells(&name) + 2);
    // A fact shows only with room for a few of its cells.
    if room > column && !value.fact.is_empty() {
        line = panel::fit(line, column, None);
        let full = text::clean(&value.fact).replace('\n', " ");
        let fact = text::ellipsize(&full, room - column);
        highlighted_shifted(&mut line, &fact, &hit.fact, 0, MUTED);
    }
    panel::spread(line, right, end, None)
}

/// The value typed for this menu.
fn field_render(menu: &Selector) -> Option<Field> {
    let placeholder = match &menu.purpose {
        Purpose::Commands { .. } => "Filter".into(),
        _ if menu.searchable => format!("Filter {}", noun(menu)),
        _ => return None,
    };
    // The whole value: the sheet wraps it and keeps the caret in view.
    let (value, caret) = menu.editor.viewport(usize::MAX);
    Some(Field {
        value,
        caret,
        placeholder,
    })
}

pub(super) fn badge(badge: Option<&Badge>) -> Line {
    let mut line = Line::default();
    match badge {
        Some(Badge::Current) => line.push("current", ACCENT),
        Some(Badge::Default) => line.push("default", MUTED),
        Some(Badge::Note(note)) => line.push(note, MUTED),
        None => {}
    }
    line
}
