#[cfg(test)]
use super::State;
use super::{Item, Kind};
use crate::{
    attachments::MARKER,
    tui::{
        line::Line,
        prose,
        references::syntax,
        text,
        theme::{BAD, BADGE_IDLE, BODY, LIT, MUTED, STRONG, USER_SURFACE},
    },
};

#[cfg(test)]
impl State {
    pub fn rows(&self) -> Vec<Vec<Line>> {
        let columns = self.width.max(2);
        let mut rows = Rows::default();
        (0..self.items.len())
            .map(|index| rows.render_at(&self.items, index, columns))
            .collect()
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct Rows {
    pub previous: bool,
}

/// Text width matching assistant prose: two-cell left inset, plus two-cell
/// right breathing room when the terminal is wide enough (`>= 7` columns).
fn text_width(columns: usize) -> usize {
    if columns < 4 {
        columns.max(2)
    } else if columns < 7 {
        columns - 2
    } else {
        columns - 4
    }
}

/// Fill every row of the request; chips retain their own surfaces. Align text
/// with assistant prose using an upright `→ ` in the left two-cell inset on
/// the opening row and two spaces on continuation rows.
fn request(value: &str, columns: usize) -> Vec<Line> {
    let width = text_width(columns);
    let Chips {
        line,
        positions,
        source,
        ..
    } = chips(&text::clean(value), width);
    line.on(USER_SURFACE)
        .at_source(0)
        .into_wrapped(width, true)
        .enumerate()
        .map(|(index, mut line)| {
            if let Some(origin) = &mut line.origin {
                origin.character = source.original(positions.original(origin.character));
            }
            if columns >= 4 {
                let (prefix, style) = if index == 0 {
                    ("→ ", STRONG)
                } else {
                    ("  ", MUTED)
                };
                line = line.indent(prefix, style);
            }
            line
        })
        .collect()
}

/// `[1# Image]` and `[2# File: wake.log]` become ` Image ` and ` wake.log `, and
/// the references the composer draws become ` $review ` and ` @AGENTS.md `, in LIT
/// on the quiet badge surface. Inner spaces never break; a reference wider than
/// `columns` is shortened on screen only, and chips that touch keep one plain cell
/// between them so wrapping can separate them.
fn chips(value: &str, columns: usize) -> Chips {
    // Each label stands for its attachment marker, a reference boundary as in the composer.
    let mut source = String::with_capacity(value.len());
    let mut positions = Positions::default();
    let mut labels = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find('[') {
        let tail = &rest[start + 1..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let label = tail[digits..]
            .strip_prefix("# ")
            .and_then(|label| label.find(']').map(|end| &label[..end]))
            .filter(|label| digits > 0 && !label.is_empty());
        let Some(label) = label else {
            source.push_str(&rest[..start + 1]);
            let length = rest[..start + 1].chars().count();
            positions.advance(length, length);
            rest = tail;
            continue;
        };
        source.push_str(&rest[..start]);
        let length = rest[..start].chars().count();
        positions.advance(length, length);
        source.push(MARKER);
        let name = label.strip_prefix("File: ").unwrap_or(label);
        labels.push(format!(
            " {} ",
            text::ellipsize(name, columns.saturating_sub(2))
        ));
        let end = digits + 2 + label.len() + 1;
        positions.advance(1, rest[start..start + 1 + end].chars().count());
        rest = &tail[end..];
    }
    source.push_str(rest);
    let length = rest.chars().count();
    positions.advance(length, length);
    let mut chips = Chips {
        source: positions,
        ..Chips::default()
    };
    let mut labels = labels.into_iter();
    let mut text = |chips: &mut Chips, value: &str| {
        for (index, part) in value.split(MARKER).enumerate() {
            if index > 0 {
                chips.chip(&labels.next().unwrap_or_default(), 1);
            }
            chips.text(part);
        }
    };
    let mut at = 0;
    for reference in syntax::chips(&source) {
        text(&mut chips, &source[at..reference.start]);
        let name = text::ellipsize(&source[reference.clone()], columns.saturating_sub(2).max(1));
        chips.chip(
            &format!(" {name} "),
            source[reference.clone()].chars().count(),
        );
        at = reference.end;
    }
    text(&mut chips, &source[at..]);
    chips
}

#[derive(Default)]
struct Chips {
    line: Line,
    touching: bool,
    positions: Positions,
    source: Positions,
}

impl Chips {
    fn text(&mut self, value: &str) {
        self.line.push(value, MUTED.italic());
        let length = value.chars().count();
        self.positions.advance(length, length);
        self.touching &= value.is_empty();
    }

    fn chip(&mut self, value: &str, source_length: usize) {
        if self.touching {
            self.line.push(" ", MUTED.italic());
            self.positions.advance(1, 0);
        }
        self.line
            .push_on(&value.replace(' ', "\u{a0}"), LIT, BADGE_IDLE);
        self.positions.advance(value.chars().count(), source_length);
        self.touching = true;
    }
}

/// Source character positions after display-only insertions and replacements.
/// Only changes in length need an entry; ordinary prose keeps a linear mapping.
#[derive(Default)]
struct Positions {
    display: usize,
    source: usize,
    changes: Vec<(usize, usize)>,
}

impl Positions {
    fn advance(&mut self, display: usize, source: usize) {
        self.display += display;
        self.source += source;
        if display != source {
            self.changes.push((self.display, self.source));
        }
    }

    fn original(&self, character: usize) -> usize {
        let index = self
            .changes
            .partition_point(|(display, _)| *display <= character);
        let (display, source) = index
            .checked_sub(1)
            .map_or((0, 0), |index| self.changes[index]);
        source + character - display
    }
}

impl Rows {
    #[cfg(test)]
    pub fn render(&mut self, item: &Item, columns: usize) -> Vec<Line> {
        self.render_at(std::slice::from_ref(item), 0, columns)
    }
    pub fn render_at(&mut self, items: &[Item], index: usize, columns: usize) -> Vec<Line> {
        let item = &items[index];
        if !item.is_visible() {
            return Vec::new();
        }
        let lines = match item {
            Item::Streaming { text } => prose::render(text, columns),
            Item::Text {
                kind: Kind::User,
                text,
            } => request(text, columns),
            Item::Text {
                kind: Kind::Assistant,
                text,
            } => prose::render(text, columns),
            Item::Text {
                kind: Kind::Error,
                text,
            } => Line::new(&text::clean(text), BODY)
                .at_source(0)
                .wrap(columns.saturating_sub(2), true)
                .into_iter()
                .enumerate()
                .map(|(index, line)| line.indent(if index == 0 { "✕ " } else { "  " }, BAD.bold()))
                .collect(),
            Item::TurnSummary { elapsed, usage } => {
                // The summary closes the current turn, not a separate block.
                self.previous = true;
                return vec![crate::tui::activity::summary(*elapsed, *usage, columns)];
            }
            Item::Text { .. } => Vec::new(),
            Item::Tool { presentation, .. } => presentation.trace.rows(items, columns),
        };
        let mut lines = lines;
        self.finish(&mut lines);
        lines
    }
    pub fn finish(&mut self, lines: &mut Vec<Line>) {
        if !lines.is_empty() {
            if self.previous {
                lines.insert(0, Line::default());
            }
            self.previous = true;
        }
    }
}
