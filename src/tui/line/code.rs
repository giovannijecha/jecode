use super::{Line, Origin, StyledLine};
use crate::tui::theme::CODE_TEXT;

/// A row never starts with a separator or a closer; it stays with its token.
const CLOSERS: &str = ",;)]}";
/// A row may end after a separator, a bracket or the end of a tag.
const OPENERS: &str = ",;{}()[]>";

/// Glyphs `start..end` of a code line on one row, after `hang` cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    start: usize,
    end: usize,
    hang: usize,
}

/// A code line measured once for token-aware wrapping. Rows break after a
/// space or a separator, before `.` or `=` only when nothing better fits, and
/// inside a token only when it is longer than the row. Continuations hang
/// under the code's own indentation; their origins skip the hang, so every
/// row still maps to its source characters.
struct Code {
    styled: StyledLine,
    background: Option<crate::tui::theme::Surface>,
    origin: Option<Origin>,
    // The cells before each glyph, then the total.
    offsets: Vec<usize>,
}

impl Line {
    /// Every row of this code line, each at most `width` cells.
    pub(in crate::tui) fn code(&self, width: usize, markup: bool) -> Vec<Line> {
        let code = Code::new(self);
        code.rows(&code.layout(width, markup))
    }
}

impl Code {
    fn new(line: &Line) -> Self {
        let styled = line.glyphs();
        let mut offsets = Vec::with_capacity(styled.glyphs.len() + 1);
        let mut cells = 0;
        for glyph in &styled.glyphs {
            offsets.push(cells);
            cells += glyph.cells;
        }
        offsets.push(cells);
        Self {
            styled,
            background: line.background,
            origin: line.origin,
            offsets,
        }
    }

    fn len(&self) -> usize {
        self.styled.glyphs.len()
    }

    fn cells(&self, start: usize, end: usize) -> usize {
        self.offsets[end] - self.offsets[start]
    }

    /// The first character of glyph `at`, or NUL past the end.
    fn at(&self, at: usize) -> char {
        self.styled
            .glyphs
            .get(at)
            .map_or('\0', |glyph| self.styled.characters[glyph.start].0)
    }

    fn layout(&self, width: usize, markup: bool) -> Vec<Row> {
        let width = width.max(1);
        let length = self.len();
        let indent = (0..length).take_while(|&at| self.at(at) == ' ').count();
        let hang = (indent + 2).min(width / 2);
        let mut rows: Vec<Row> = Vec::new();
        let mut position = 0;
        loop {
            let first = rows.is_empty();
            if !first {
                while position < length && self.at(position) == ' ' {
                    position += 1;
                }
            }
            if !first && position >= length {
                break;
            }
            let mut hang = if first { 0 } else { hang };
            if position < length {
                // A glyph wider than the room beside the hang drops the hang.
                hang = hang.min(width.saturating_sub(self.cells(position, position + 1)));
            }
            let room = width.saturating_sub(hang);
            let end = self.split(position, room, markup);
            rows.push(Row {
                start: position,
                end,
                hang,
            });
            if end == length {
                break;
            }
            position = end;
        }
        rows
    }

    /// In markup, break before a tag if that fills at least 60% of the row.
    fn split(&self, start: usize, room: usize, markup: bool) -> usize {
        let length = self.len();
        let mut limit = start;
        while limit < length && self.cells(start, limit + 1) <= room {
            limit += 1;
        }
        if limit >= length {
            return length;
        }
        let first = (start..limit)
            .find(|&at| self.at(at) != ' ')
            .unwrap_or(limit);
        let (mut tag, mut good, mut fair) = (None, None, None);
        for at in first + 1..=limit {
            let (here, before) = (self.at(at), self.at(at - 1));
            if markup && here == '<' {
                tag = Some(at);
            }
            if CLOSERS.contains(here)
                // Nor inside a run of openers and quotes: `('(` stays together.
                || "([{".contains(before) && (at < 2 || "([{'\"`".contains(self.at(at - 2)))
            {
                continue;
            }
            if here == ' ' || OPENERS.contains(before) {
                good = Some(at);
            } else if matches!(here, '.' | '=') {
                fair = Some(at);
            }
        }
        let fills = |at: usize| self.cells(start, at) * 10 >= room * 6;
        if let Some(tag) = tag.filter(|&at| fills(at)) {
            return tag;
        }
        if let Some(at) = good.or(fair) {
            return at;
        }
        // Inside a long token; the next row still never opens with a closer.
        let mut end = limit.max(start + 1);
        while end > start + 1 && CLOSERS.contains(self.at(end)) {
            end -= 1;
        }
        end
    }

    fn rows(&self, layout: &[Row]) -> Vec<Line> {
        layout
            .iter()
            .map(|row| {
                let character = self
                    .styled
                    .glyphs
                    .get(row.start)
                    .map_or(self.styled.characters.len(), |glyph| glyph.start);
                let mut line = Line {
                    background: self.background,
                    origin: self.origin.map(|origin| Origin {
                        character: origin.character + character,
                        ..origin
                    }),
                    ..Line::default()
                };
                if row.hang > 0 {
                    line.push(&" ".repeat(row.hang), CODE_TEXT);
                }
                for glyph in &self.styled.glyphs[row.start..row.end] {
                    line.push_glyph(&self.styled.characters, glyph, None);
                }
                line
            })
            .collect()
    }
}
