//! Rendering for the chat composer.

use super::{panel, window};
use crate::tui::{
    line::Line,
    state::State,
    text,
    theme::{BADGE_IDLE, CURSOR, DIM, LIT, STRONG},
};

pub(super) struct Input {
    pub lines: Vec<Line>,
    pub cursor: (usize, usize),
    pub position: String,
}

/// The draft's visible window and caret.
pub(super) fn input(state: &State, columns: usize, limit: usize) -> Input {
    let editor = &state.editor;
    let placeholder = if state.activity.is_some() {
        "Queue a message"
    } else {
        "Write a message"
    };
    let limit = limit.clamp(1, window(state));
    if columns < 7 {
        let (value, column) = editor.viewport(columns, false);
        let line = if editor.text.is_empty() {
            Line::new(&text::clip(placeholder, columns), DIM).caret(0, CURSOR)
        } else {
            Line::new(&value, STRONG).caret(column, CURSOR)
        };
        return Input {
            lines: vec![line],
            cursor: (0, column),
            position: String::new(),
        };
    }
    let width = super::super::input_width(columns);
    let layout = editor.layout(width, true);
    let total = layout.rows.len();
    // Anchor the viewport stably: scroll only when the caret leaves the visible window.
    let mut start = editor.scroll().min(total.saturating_sub(limit));
    if layout.cursor.0 < start {
        start = layout.cursor.0;
    } else if layout.cursor.0 >= start + limit {
        start = layout.cursor.0 + 1 - limit;
    }
    editor.set_scroll(start);
    let end = (start + limit).min(total);
    let mut lines = Vec::new();
    let mut cursor = (0, 0);
    for index in start..end {
        let mut line = Line::default();
        if editor.text.is_empty() {
            line.push(&text::ellipsize(placeholder, width), DIM);
        } else {
            let row = &layout.rows[index];
            let mut at = 0;
            for label in &row.labels {
                line.push(&row.text[at..label.start], STRONG);
                line.push_on(&row.text[label.clone()], LIT, BADGE_IDLE);
                at = label.end;
            }
            line.push(&row.text[at..], STRONG);
        }
        if index == layout.cursor.0 {
            let column = layout.cursor.1.min(columns.saturating_sub(1));
            line = line.caret(column, CURSOR);
            cursor = (lines.len(), column);
        }
        lines.push(line);
    }
    Input {
        lines,
        cursor,
        position: panel::position(start, end, total),
    }
}
