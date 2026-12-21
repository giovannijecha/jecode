use super::{CODE_SURFACE, CODE_TEXT, Line};
use crate::tui::theme::{BAD, GOOD};

// A unified diff can go straight from a hunk to the next file's headers,
// without a `diff --git` separator. Count source lines, not wrapped rows.
#[derive(Clone, Copy, Default)]
pub(super) struct Hunk {
    old: usize,
    new: usize,
}

impl Hunk {
    pub(super) fn line(&mut self, value: &str) -> Line {
        let plain = || Line::new(value, CODE_TEXT).on(CODE_SURFACE);
        if let Some(header) = value.strip_prefix("@@") {
            let mut fields = header.split_ascii_whitespace();
            self.old = count(fields.next(), '-');
            self.new = count(fields.next(), '+');
            return plain();
        }
        if self.old == 0
            && self.new == 0
            && (value.starts_with("--- ") || value.starts_with("+++ "))
        {
            return plain();
        }
        let style = match value.as_bytes().first() {
            Some(b'-') => {
                self.old = self.old.saturating_sub(1);
                BAD
            }
            Some(b'+') => {
                self.new = self.new.saturating_sub(1);
                GOOD
            }
            Some(b' ') => {
                self.old = self.old.saturating_sub(1);
                self.new = self.new.saturating_sub(1);
                return plain();
            }
            Some(b'\\') => return plain(), // No newline at end of file.
            _ => {
                *self = Self::default();
                return plain();
            }
        };
        let mut line = Line::new(&value[..1], style).on(CODE_SURFACE);
        line.push(&value[1..], CODE_TEXT);
        line
    }
}

// `-start` means one line; `-start,0` means none. Keep abbreviated `@@`
// snippets open until a separator when there are no usable counts.
fn count(field: Option<&str>, sign: char) -> usize {
    let Some(range) = field.and_then(|s| s.strip_prefix(sign)) else {
        return usize::MAX;
    };
    range
        .split_once(',')
        .map_or(1, |(_, n)| n.parse().unwrap_or(usize::MAX))
}
