mod field;

use super::{
    commands,
    panel::{self, Key, Part, Sheet, key},
    references, routing,
};
use crate::tui::{
    line::Line,
    motion,
    selector::{Badge, Choice, Hit, Purpose, Selector},
    text,
    theme::{ACCENT, BAD, BODY, MUTED, STRONG, Style},
};

/// The word `current` and the gap before it.
const CHIP: usize = 9;

pub(super) fn sheet(menu: &Selector, columns: usize) -> Sheet<'_> {
    let width = panel::text_width(columns);
    let working = matches!(menu.purpose, Purpose::Sessions { working: true, .. });
    let title = if working {
        "Deleting conversation…"
    } else {
        &menu.title
    };
    let head = match &menu.purpose {
        Purpose::Routing { entries, .. } if !menu.filtered.is_empty() => {
            let columns = routing::Columns::new(entries, table_width(menu, columns));
            columns
                .measured()
                .then(|| Line::new("  ", MUTED).append(columns.header()))
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    };
    let body: panel::Body = match menu.purpose {
        Purpose::Key(_) | Purpose::AutoCompact => Box::new(|_| Vec::new()),
        // The message wraps so a sign-in link stays whole.
        Purpose::Loading => Box::new(move |_| {
            let frame = motion::frame();
            let mut line = motion::caret(frame, None);
            line.push(" ", MUTED);
            line = line.append(motion::shimmer(&menu.message, frame, false));
            line.wrap(width, true)
                .into_iter()
                .map(|row| (panel::indent(row, columns), Part::Keep))
                .collect()
        }),
        Purpose::Commands { .. } => Box::new(move |room| commands::palette(menu, columns, room)),
        _ => Box::new(move |room| list(menu, columns, room)),
    };
    Sheet {
        title: match &menu.purpose {
            Purpose::Files(browser) => references::title(browser, columns),
            _ => panel::title(menu.parent, title, &menu.context),
        },
        aside: aside(menu),
        field: field::render(menu),
        draft_caret: false,
        head,
        body,
        total: None,
        tail: Box::new(move |_| ending(menu, width)),
        confirming: menu.delete_target().is_some()
            || matches!(
                menu.purpose,
                Purpose::Account {
                    confirm_sign_out: true
                }
            ),
    }
}

fn noun(menu: &Selector) -> String {
    match &menu.purpose {
        Purpose::Models { .. } => "models".into(),
        Purpose::Providers { .. } => "providers".into(),
        Purpose::ProviderGroups { .. } => "provider groups".into(),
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
        Purpose::Skills { .. } => count("skill"),
        Purpose::Files(_) => references::aside(menu),
        Purpose::Models { .. } => count("model"),
        Purpose::Providers { .. } => count("provider"),
        Purpose::ProviderGroups { .. } => count("group"),
        Purpose::Accounts => text::counted(
            menu.options
                .iter()
                .filter(|row| matches!(row.choice, Choice::Account(_)))
                .count(),
            "account",
        ),
        Purpose::Sessions { .. } if !menu.options.is_empty() => count("conversation"),
        Purpose::Efforts { defaults: true, .. } | Purpose::Settings => "new conversations".into(),
        Purpose::Routing { entries, .. } if entries.iter().any(|entry| entry.metrics.is_some()) => {
            "30-min medians · $/M after discounts".into()
        }
        Purpose::Mode { default } => format!("new conversations use {}", default.name()),
        Purpose::DefaultMode | Purpose::InitialMode { .. } => "new conversations".into(),
        Purpose::Key(_) => "~/.jecode/config.json".into(),
        Purpose::AutoCompact | Purpose::Context => "this and new conversations".into(),
        Purpose::PromptCache => "Claude models".into(),
        Purpose::Theme => "this and new conversations".into(),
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
        Purpose::Skills { .. } | Purpose::Files(_) => return references::keys(menu, width),
        Purpose::Sessions { working: true, .. } => vec![key("Ctrl+Q", "quit after cleanup")],
        Purpose::Sessions { .. } if deleting => {
            return panel::confirm(
                "Delete conversation and files, stop processes?",
                &[key("Enter", "delete"), key("Esc", "cancel")],
                width,
            );
        }
        Purpose::ApiKeys { .. } if deleting => {
            return panel::confirm(
                "Remove this saved key?",
                &[key("Enter", "remove"), key("Esc", "cancel")],
                width,
            );
        }
        Purpose::ApiKeys { .. } if menu.options.iter().any(|option| option.badge.is_some()) => {
            vec![
                key("↑↓", "move").optional(),
                key("Enter", "choose"),
                key("Ctrl+D", "remove"),
                close[0],
            ]
        }
        Purpose::Account {
            confirm_sign_out: true,
        } => {
            return panel::confirm(
                "Sign out of this account?",
                &[key("Enter", "sign out"), key("Esc", "cancel")],
                width,
            );
        }
        Purpose::Sessions { .. } if menu.options.is_empty() => close.to_vec(),
        Purpose::Sessions { failure, .. } => {
            let mut keys = vec![
                key("↑↓", "move").optional(),
                key("Enter", "resume"),
                key("Ctrl+D", "delete"),
            ];
            if failure.is_some() {
                keys.push(key("Tab", "details"));
            }
            keys.push(close[0]);
            keys
        }
        Purpose::Key(_) => vec![key("Enter", "validate and save"), close[0]],
        Purpose::AutoCompact => vec![key("Enter", "save"), close[0]],
        Purpose::Loading if menu.title == "Sign out" => vec![],
        Purpose::Loading => close.to_vec(),
        Purpose::Settings | Purpose::Context => vec![
            key("↑↓", "move").optional(),
            key("Enter", "change"),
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
    panel::keys(&keys, width, true)
}

/// The routing table's width beside the marker and the word `current`.
fn table_width(menu: &Selector, columns: usize) -> usize {
    let chip = if menu.options.iter().any(|option| option.badge.is_some()) {
        CHIP
    } else {
        0
    };
    columns.saturating_sub(4 + chip).max(1)
}

fn list(menu: &Selector, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let empty = if let Some(empty) = references::empty(menu) {
        Some(empty)
    } else if menu.options.is_empty() && matches!(menu.purpose, Purpose::Sessions { .. }) {
        Some(("No saved conversations".into(), MUTED))
    } else if menu.filtered.is_empty() {
        Some(("No matching option".into(), MUTED))
    } else {
        None
    };
    let notes = match &menu.purpose {
        Purpose::Sessions { details, .. } if !menu.filtered.is_empty() => {
            let hit = &menu.filtered[menu.selected];
            let detail = &details[hit.index];
            let width = panel::text_width(columns);
            let time = crate::sessions::date_time(detail.created);
            let mut started = if width >= 28 {
                format!("Started {time}")
            } else {
                time
            };
            if text::cells(&started) + 3 + text::cells(&detail.backend) <= width {
                started.push_str(&format!(" · {}", detail.backend));
            }
            let mut notes = vec![started];
            if !detail.preview.is_empty() {
                let label = if width < 28 {
                    ""
                } else if detail.prompts == 0 {
                    "Preview: "
                } else {
                    "First request: "
                };
                notes.push(format!("{label}{}", detail.preview));
            }
            notes
        }
        Purpose::Routing { notes, .. } => notes.clone(),
        Purpose::Skills { .. } | Purpose::Files(_) => references::notes(menu),
        _ => Vec::new(),
    };
    let notes = notes.as_slice();
    if let Some((empty, style)) = empty {
        // A long reason, such as an unreadable folder's, wraps rather than losing its cause.
        let mut rows: Vec<(Line, Part)> = Line::new(&empty, style)
            .wrap(panel::text_width(columns), true)
            .into_iter()
            .map(|row| (panel::indent(row, columns), Part::Keep))
            .collect();
        rows.extend(notes.iter().map(|note| note_row(note, columns)));
        return rows;
    }
    // Panel-wide notes follow the list within the same room; a short list keeps them.
    let total = menu.filtered.len();
    let notes = if room > notes.len() + 1 || total + notes.len() <= room {
        notes
    } else {
        &[]
    };
    let limit = room - notes.len();
    let start = panel::start(menu.selected, total, limit);
    let table = match &menu.purpose {
        Purpose::Routing { entries, .. } => Some((
            entries,
            routing::Columns::new(entries, table_width(menu, columns)),
        )),
        _ => None,
    };
    let names = name_width(menu, panel::text_width(columns));
    let shown: Vec<_> = menu
        .filtered
        .iter()
        .enumerate()
        .skip(start)
        .take(limit)
        .map(|(index, hit)| {
            let on = index == menu.selected;
            let content = match &table {
                Some((entries, table)) => {
                    let width = table_width(menu, columns);
                    let option = &menu.options[hit.index];
                    let row = panel::fit(table.row(&entries[hit.index], width), width, None);
                    panel::option(
                        row,
                        badge(option.badge.as_ref()),
                        on,
                        false,
                        columns.saturating_sub(2),
                    )
                }
                None if matches!(menu.purpose, Purpose::Files(_)) => {
                    references::file_row(menu, hit, on, columns)
                }
                None => option(menu, hit, on, names, columns),
            };
            panel::choice(content, on, columns)
        })
        .collect();
    let mut rows: Vec<(Line, Part)> = panel::window(shown, start, total, limit, columns)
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
        .collect();
    rows.extend(notes.iter().map(|note| note_row(note, columns)));
    rows
}

fn note_row(note: &str, columns: usize) -> (Line, Part) {
    (
        panel::indent(
            Line::new(&text::clean(note).replace('\n', " "), MUTED),
            columns,
        ),
        Part::Header,
    )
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
    for (position, character) in value.chars().enumerate() {
        line.push(
            &character.to_string(),
            if matched.contains(&position) {
                ACCENT.bold()
            } else {
                style
            },
        );
    }
}

/// The marker, the name at column 2 with its match, the fact in its column
/// and the badge ending two cells before the edge.
fn option(menu: &Selector, hit: &Hit, on: bool, names: usize, columns: usize) -> Line {
    let value = &menu.options[hit.index];
    let deleting = menu.delete_target() == Some(hit.index);
    let end = columns.saturating_sub(2);
    let mut line = Line::default();
    let style = if deleting { BAD } else { STRONG };
    // The badge leaves before the marker and a few cells of the name.
    let min_name = if matches!(menu.purpose, Purpose::Sessions { .. }) {
        text::cells(&value.name)
    } else {
        4
    };
    let right = Some(badge(value.badge.as_ref()))
        .filter(|right| end >= 2 + min_name + 2 + panel::cells(right))
        .unwrap_or_default();
    let badge = panel::cells(&right);
    let room = end.saturating_sub(2 + badge + if badge > 0 { 2 } else { 0 });
    let name = text::ellipsize(&text::clean(&value.name), room);
    highlighted(&mut line, &name, &hit.name, style);
    let column = names.max(text::cells(&name) + 2);
    // Saved settings read as values; other facts describe the option.
    let tone = match &menu.purpose {
        Purpose::Settings | Purpose::Context => BODY,
        _ => MUTED,
    };
    // A fact shows only with room for a few of its cells.
    if room >= column + 6 && (!value.fact.is_empty() || matches!(value.choice, Choice::Session(_)))
    {
        line = panel::fit(line, column, None);
        let fact = match &menu.purpose {
            Purpose::Sessions { details, .. } => {
                session_fact(&value.fact, details[hit.index].prompts, room - column)
            }
            _ => text::ellipsize(&text::clean(&value.fact), room - column),
        };
        highlighted(&mut line, &fact, &hit.fact, tone);
    }
    panel::option(line, right, on, deleting, end)
}

/// Keep a partial model useful; show the prompt count only as a whole.
pub(super) fn session_fact(model: &str, prompts: usize, width: usize) -> String {
    let model = text::clean(model).replace('\n', " ");
    let count = text::counted(prompts, "prompt");
    if model.is_empty() {
        return text::ellipsize(&count, width);
    }
    let fact = format!("{model} · {count}");
    if text::cells(&fact) <= width {
        fact
    } else {
        text::ellipsize(&model, width)
    }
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
