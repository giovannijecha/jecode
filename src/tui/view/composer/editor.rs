//! Rendering for the chat composer.

use super::{panel, window};
use crate::tui::{
    line::Line,
    motion::WriteHint,
    state::State,
    text,
    theme::{BADGE_IDLE, CURSOR, DIM, LIT, MUTED, STRONG},
};

pub(super) struct Input {
    pub lines: Vec<Line>,
    pub cursor: (usize, usize),
    pub position: String,
}

fn placeholder(state: &State, columns: usize) -> Line {
    let width = super::super::placeholder_width(columns);
    let busy = state.activity.is_some();
    let label = if busy {
        "Queue a message"
    } else {
        WriteHint::LABEL
    };
    let label = if width == columns {
        text::clip(label, width)
    } else {
        text::ellipsize(label, width)
    };
    if busy {
        Line::new(&label, DIM)
    } else {
        state.write_hint.line(&label)
    }
}

/// The draft's visible window and caret.
pub(super) fn input(state: &State, columns: usize, limit: usize) -> Input {
    let editor = &state.editor;
    if editor.text.is_empty() {
        editor.set_scroll(0);
        let line = placeholder(state, columns).caret(0, CURSOR);
        let (line, column) = if columns >= 7 {
            (line.indent("→ ", STRONG), 2)
        } else {
            (line, 0)
        };
        return Input {
            lines: vec![line],
            cursor: (0, column),
            position: String::new(),
        };
    }
    if columns < 7 {
        let (value, column) = editor.viewport(columns);
        return Input {
            lines: vec![Line::new(&value, STRONG).caret(column, CURSOR)],
            cursor: (0, column),
            position: String::new(),
        };
    }
    let limit = limit.clamp(1, window(state));
    let width = super::super::input_width(columns);
    let layout = editor.layout(width);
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
        let row = &layout.rows[index];
        let mut at = 0;
        for label in &row.labels {
            line.push(&row.text[at..label.start], STRONG);
            line.push_on(&row.text[label.clone()], LIT, BADGE_IDLE);
            at = label.end;
        }
        line.push(&row.text[at..], STRONG);
        if index == layout.cursor.0 {
            let column = layout.cursor.1.min(width);
            line = line.caret(column, CURSOR);
            cursor = (lines.len(), (column + 2).min(columns.saturating_sub(1)));
        }
        let (prefix, style) = if index == 0 {
            ("→ ", STRONG)
        } else {
            ("  ", MUTED)
        };
        lines.push(line.indent(prefix, style));
    }
    Input {
        lines,
        cursor,
        position: panel::position(start, end, total),
    }
}

/// Draw the active filter at the same origin as the draft.
pub(super) fn field_rows(
    field: &panel::Field,
    columns: usize,
    limit: usize,
) -> (Vec<Line>, (usize, usize)) {
    let width = columns.max(1);
    if field.value.is_empty() {
        let line = Line::new(&field.placeholder, DIM);
        return (vec![line.shortened(columns).caret(0, CURSOR)], (0, 0));
    }
    // Split at the width, finding the caret's row and cell as it passes.
    let mut parts = vec![String::new()];
    let (mut cells, mut at, mut caret) = (0, 0, None);
    for glyph in crate::tui::text::glyphs(&field.value) {
        if cells > 0 && cells + glyph.cells > width {
            parts.push(String::new());
            cells = 0;
        }
        if caret.is_none() && at >= field.caret {
            caret = Some((parts.len() - 1, cells));
        }
        parts.last_mut().unwrap().push_str(glyph.text);
        cells += glyph.cells;
        at += glyph.cells;
    }
    // A caret past the last glyph needs a cell of its own.
    if caret.is_none() && cells >= columns {
        parts.push(String::new());
        cells = 0;
    }
    let (row, cell) = caret.unwrap_or((parts.len() - 1, cells));
    let limit = limit.max(1);
    let first = row
        .saturating_sub(limit / 2)
        .min(parts.len().saturating_sub(limit));
    let shown = parts.len().min(first + limit);
    let mut lines = Vec::with_capacity(shown - first);
    for (index, part) in parts.iter().enumerate().take(shown).skip(first) {
        let mut line = Line::new(part, STRONG).shortened(columns);
        if index == row {
            line = line.caret(cell.min(width - 1), CURSOR);
        }
        lines.push(line);
    }
    (lines, (row - first, cell.min(width - 1)))
}
