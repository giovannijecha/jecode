//! Only the opening row uses the reply's two-cell inset for a dot.
use super::{line::Line, markdown, theme::BODY};

// Leave room for a wide glyph at tiny widths, and symmetric two-cell margins
// (`[2..columns - 2]`) once the terminal is at least 7 columns wide.
fn width(columns: usize) -> usize {
    if columns < 4 {
        columns.max(2)
    } else if columns < 7 {
        columns - 2
    } else {
        columns - 4
    }
}

fn inset(lines: &mut [Line], columns: usize, first: bool) {
    if columns >= 4 {
        for (index, line) in lines.iter_mut().enumerate() {
            let prefix = if first && index == 0 { "● " } else { "  " };
            *line = std::mem::take(line).indent(prefix, BODY);
        }
    }
}

pub(super) fn render(value: &str, columns: usize) -> Vec<Line> {
    Rows::new(value, columns).flatten().collect()
}

pub(super) struct Rows {
    markdown: markdown::Rows,
    columns: usize,
    first: bool,
}

impl Rows {
    pub fn new(value: &str, columns: usize) -> Self {
        Self {
            markdown: markdown::Rows::new(value, width(columns)),
            columns,
            first: true,
        }
    }
}

impl Iterator for Rows {
    type Item = Vec<Line>;
    fn next(&mut self) -> Option<Self::Item> {
        let mut lines = self.markdown.next()?;
        inset(&mut lines, self.columns, self.first);
        self.first &= lines.is_empty();
        Some(lines)
    }
}

pub(super) struct Stream {
    markdown: markdown::Stream,
    columns: usize,
}

impl Stream {
    pub fn new(value: &str, columns: usize) -> Self {
        Self {
            markdown: markdown::Stream::new(value, width(columns)),
            columns,
        }
    }
    pub fn update(&mut self, value: &str, columns: usize) -> Option<usize> {
        // Tiny widths can gain or lose the inset without changing the text width.
        if (self.columns < 4) != (columns < 4) {
            *self = Self::new(value, columns);
            return Some(0);
        }
        self.columns = columns;
        self.markdown.update(value, width(columns))
    }
    pub fn advance(&mut self, lines: &mut Vec<Line>, prefix: usize, max_rows: usize) {
        let start = lines.len();
        self.markdown.advance(lines, max_rows);
        inset(&mut lines[start..], self.columns, start == prefix);
    }
    pub fn ready(&self) -> bool {
        self.markdown.ready()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_line_has_a_dot_and_all_paragraphs_hang_two_cells() {
        for columns in [40, 80] {
            let lines = render(
                "A long assistant paragraph that wraps onto another line at narrow widths.\n\nThe second paragraph keeps the same indent.",
                columns,
            );
            assert!(lines[0].plain().starts_with("● A long"));
            assert!(lines[1..].iter().all(|line| line.plain().starts_with("  ")));
            assert!(lines.iter().all(|line| line.spans[0].background.is_none()));
            assert!(
                lines
                    .iter()
                    .all(|line| super::super::text::cells(&line.plain()) <= columns)
            );
        }
    }

    #[test]
    fn streamed_markdown_matches_settled_voice_through_rewrites_and_resizes() {
        let mut stream = Stream::new("First", 40);
        let mut lines = vec![Line::default()];
        for (value, columns) in [
            ("First", 40),
            ("First paragraph.\n\nSecond **paragraph**.", 40),
            ("| Name | Value |\n| --- | --- |\n| item | ready |", 80),
            ("```js\nconst value = 42;\n```\n\nDone.", 40),
        ] {
            if let Some(keep) = stream.update(value, columns) {
                lines.truncate(keep.max(1));
            }
            for _ in 0..100 {
                stream.advance(&mut lines, 1, 1);
                if stream.ready() {
                    break;
                }
            }
            assert!(stream.ready());
            assert_eq!(&lines[1..], render(value, columns));
        }
    }
}
