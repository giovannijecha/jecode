//! One question above the answer editor. The chat draft never owns this caret.
use super::panel::{self, Part, key};
use crate::{
    ask::Request,
    tui::{
        ask::Panel,
        line::Line,
        state::State,
        text,
        theme::{CURSOR, HAIRLINE, MUTED, SELECTED_SURFACE, STRONG, WARNING},
    },
};

pub(in crate::tui) struct Window {
    pub start: usize,
    pub total: usize,
    pub room: usize,
    pub text: usize,
}

struct Question {
    rows: Vec<Line>,
    focus: std::ops::Range<usize>,
    field: Vec<Line>,
    caret: (usize, usize),
    keys: Vec<Line>,
    window: Window,
}

fn layout(request: &Request, panel: &Panel, columns: usize, height: usize) -> Question {
    let question = &request.questions[panel.step];
    let entry = panel.entry();
    let mut hints = vec![];
    if panel.step > 0 {
        hints.push(key("Shift+Tab", "previous").optional());
    }
    if !question.options.is_empty() {
        hints.push(key("↑↓", "move").optional());
        hints.push(key(
            "Space",
            if question.is_multiple() {
                "toggle"
            } else {
                "choose"
            },
        ));
    }
    hints.push(key(
        "Enter",
        if panel.step + 1 < request.questions.len() {
            "next"
        } else if panel.step == 0 {
            "send"
        } else {
            "send all"
        },
    ));
    hints.push(key("Esc", "dismiss"));
    let keys = panel::keys(&hints, columns.saturating_sub(4), false);
    let text = columns.saturating_sub(1).max(1);
    let input = entry.editor.layout(text, false);
    let limit = (height / 3).clamp(1, 5);
    let first = panel::start(input.cursor.0, input.rows.len(), limit);
    let caret = (input.cursor.0 - first, input.cursor.1);
    let field = if entry.editor.text.is_empty() {
        let placeholder = if question.options.is_empty() {
            "Type your answer"
        } else if question.is_multiple() {
            "Add your own answer"
        } else {
            "Or type your own answer"
        };
        vec![
            Line::new(placeholder, MUTED)
                .shortened(columns)
                .caret(0, CURSOR),
        ]
    } else {
        input
            .rows
            .iter()
            .skip(first)
            .take(limit)
            .enumerate()
            .map(|(i, row)| {
                let line = Line::new(&row.text, STRONG);
                if i == caret.0 {
                    line.caret(caret.1, CURSOR)
                } else {
                    line
                }
            })
            .collect()
    };
    let mut rows = Line::new(&text::clean(&question.question), STRONG.bold()).wrap(text, true);
    if !question.context.is_empty() {
        rows.extend(Line::new(&text::clean(&question.context), MUTED).wrap(text, true));
    }
    let focus = options(&mut rows, question, panel, text);
    let room = height
        .saturating_sub(3 + field.len() + usize::from(panel.warning.is_some()))
        .max(1);
    let total = rows.len();
    let start = panel
        .top
        .unwrap_or_else(|| focus.end.saturating_sub(room).min(focus.start))
        .min(total.saturating_sub(room));
    Question {
        rows,
        focus,
        field,
        caret,
        keys,
        window: Window {
            start,
            total,
            room,
            text,
        },
    }
}

/// The focused choice can occupy more than one physical row.
fn options(
    rows: &mut Vec<Line>,
    question: &crate::ask::Question,
    panel: &Panel,
    text: usize,
) -> std::ops::Range<usize> {
    let entry = panel.entry();
    let mut focus = 0..0;
    let labels = question
        .options
        .iter()
        .map(|o| text::cells(&o.label))
        .max()
        .unwrap_or(0);
    for (index, option) in question.options.iter().enumerate() {
        let on = entry.row == index;
        let mark = if entry.picked.contains(&index) {
            "● "
        } else {
            "○ "
        };
        let mut name = Line::new(mark, MUTED);
        name.push(
            &text::clean(&option.label).replace('\n', " "),
            if on { STRONG.bold() } else { STRONG },
        );
        // Keep short options aligned, but never ellipsize the words that
        // distinguish two choices or drop their consequences on narrow screens.
        let description = text::clean(&option.description).replace('\n', " ");
        let badge = if option.recommended {
            "recommended"
        } else {
            ""
        };
        let reserved = if badge.is_empty() { 0 } else { badge.len() + 2 };
        let inline =
            !description.is_empty() && labels + 4 + text::cells(&description) + reserved <= text;
        if inline {
            name.push(
                &" ".repeat((labels + 4).saturating_sub(panel::cells(&name))),
                MUTED,
            );
            name.push(&description, MUTED);
        }
        let first = rows.len();
        if panel::cells(&name) + reserved <= text {
            rows.push(panel::spread(name, Line::new(badge, MUTED), text, None));
        } else {
            if !badge.is_empty() {
                name.push("  ", MUTED);
                name.push(badge, MUTED);
            }
            rows.extend(name.wrap(text, true));
        }
        if !inline && !description.is_empty() {
            let indent = if text >= 4 { "  " } else { "" };
            rows.extend(
                Line::new(&description, MUTED)
                    .wrap(text - indent.len(), true)
                    .into_iter()
                    .map(|line| line.indent(indent, MUTED)),
            );
        }
        if on {
            focus = first..rows.len();
        }
    }
    focus
}

pub(super) fn window(state: &State) -> Option<Window> {
    let height = super::chrome_height(state).min(state.height);
    let room = super::composer::panel_height(state, height);
    Some(
        layout(
            state.question.as_ref()?,
            state.ask_panel.as_ref()?,
            state.width.max(1),
            room,
        )
        .window,
    )
}

pub(super) fn block(
    request: &Request,
    panel: &Panel,
    columns: usize,
    height: usize,
) -> (Vec<Line>, Option<(usize, usize)>) {
    let Question {
        rows,
        focus,
        field,
        caret,
        keys,
        window,
    } = layout(request, panel, columns, height);
    let question = &request.questions[panel.step];
    let title = panel::title(None, "Question", &question.title);
    let count = Line::new(
        &format!("{}/{}", panel.step + 1, request.questions.len()),
        MUTED,
    );
    let mut parts = vec![(
        super::composer::rule(columns, HAIRLINE, &title, &count),
        Part::Keep,
    )];
    for (at, mut row) in rows
        .into_iter()
        .enumerate()
        .skip(window.start)
        .take(window.room)
    {
        if focus.contains(&at) {
            row = panel::surfaced(panel::fit(row, columns, None), SELECTED_SURFACE);
        }
        if window.total > window.room && columns >= 7 {
            let (glyph, style) =
                panel::scrollbar(at - window.start, window.start, window.total, window.room);
            row = panel::fit(row, columns - 1, None);
            row.push(glyph, style);
        }
        parts.push((
            row,
            if focus.contains(&at) {
                Part::Keep
            } else {
                Part::Row(at)
            },
        ));
    }
    if let Some(warning) = &panel.warning {
        parts.push((
            Line::new(&text::clean(warning), WARNING).shortened(columns),
            Part::Keep,
        ));
    }
    let mut keys = keys.into_iter().rev();
    let bottom = keys.next().unwrap_or_default();
    let top = keys.next().unwrap_or_default();
    parts.push((
        super::composer::rule(columns, HAIRLINE, &[], &top),
        Part::Chrome,
    ));
    let cursor = Some((parts.len() + caret.0, caret.1));
    parts.extend(field.into_iter().map(|line| (line, Part::Draft)));
    parts.push((
        super::composer::rule(columns, HAIRLINE, &[], &bottom),
        Part::Keep,
    ));
    panel::fitted(parts, cursor, height)
}
