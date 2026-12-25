//! A large paste takes one marker in the editor, just like a file, but never
//! becomes an attachment. Expand only at the prompt / saved-draft boundary.
use super::{Editor, LIMIT, MARKER};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Paste {
    /// Zero-based ordinal among all markers (files and pastes) in the editor.
    marker: usize,
    text: String,
    label: String,
}

/// Independent of terminal dimensions: resizing never opens a folded paste.
pub(super) fn fold(text: &str) -> bool {
    const LINES: usize = 8;
    const CHARACTERS: usize = 1_000;
    text.lines().nth(LINES - 1).is_some() || text.chars().nth(CHARACTERS - 1).is_some()
}

impl Editor {
    pub(in crate::tui) fn folded(&self) -> bool {
        !self.pastes.is_empty()
    }

    /// Join two drafts without expanding their paste markers. Keep the same
    /// blank-line separator used by Prompt::join, outside folded content.
    pub(in crate::tui) fn join(mut self, other: Self) -> Self {
        let markers = self.pastes.len() + self.attachments.len();
        self.text.truncate(self.text.trim_end().len());
        self.text.push_str("\n\n");
        self.text.push_str(other.text.trim_start());
        self.attachments.extend(other.attachments);
        self.pastes
            .extend(other.pastes.into_iter().map(|mut paste| {
                paste.marker += markers;
                paste
            }));
        self.cursor = self.text.len();
        self.goal = None;
        self.typing = None;
        self
    }

    pub(super) fn paste(&mut self, text: String) -> bool {
        if text.len() > LIMIT.saturating_sub(self.expanded_len()) {
            return false;
        }
        let lines = text.lines().count();
        let unit = if lines == 1 { "line" } else { "lines" };
        let marker = self.markers(self.cursor);
        let index = self.insert_marker(marker);
        self.pastes.insert(
            index,
            Paste {
                marker,
                text,
                label: format!("Paste · {lines} {unit}"),
            },
        );
        true
    }

    /// Insert a marker and return the number of pastes before it.
    pub(super) fn insert_marker(&mut self, marker: usize) -> usize {
        let before = self.pastes.partition_point(|p| p.marker < marker);
        for paste in &mut self.pastes[before..] {
            paste.marker += 1;
        }
        self.text.insert(self.cursor, MARKER);
        self.cursor += MARKER.len_utf8();
        self.goal = None;
        self.typing = None;
        before
    }

    pub(super) fn remove_markers(&mut self, start: usize, count: usize) {
        let before = self.pastes.partition_point(|p| p.marker < start);
        let after = self.pastes.partition_point(|p| p.marker < start + count);
        self.attachments
            .drain(start - before..start + count - after);
        self.pastes.drain(before..after);
        for paste in &mut self.pastes[before..] {
            paste.marker -= count;
        }
    }

    // A real attachment separates words in the sent prompt. A folded paste
    // only does so if the corresponding edge of its payload is whitespace.
    fn paste_at(&self, byte: usize) -> Option<&str> {
        let marker = self.markers(byte);
        let index = self
            .pastes
            .binary_search_by_key(&marker, |p| p.marker)
            .ok()?;
        Some(&self.pastes[index].text)
    }

    pub(super) fn joins_left(&self, at: usize) -> bool {
        self.text[..at].ends_with(MARKER)
            && self
                .paste_at(at - MARKER.len_utf8())
                .is_some_and(|p| !p.ends_with(char::is_whitespace))
    }

    pub(super) fn joins_right(&self, at: usize) -> bool {
        self.text[at..].starts_with(MARKER)
            && self
                .paste_at(at)
                .is_some_and(|p| !p.starts_with(char::is_whitespace))
    }

    pub(super) fn expanded_len(&self) -> usize {
        self.text.len() + self.pastes.iter().map(Paste::extra).sum::<usize>()
    }

    pub(super) fn removed_len(&self, start: usize, end: usize) -> usize {
        self.expanded_cursor(end) - self.expanded_cursor(start)
    }

    pub(in crate::tui) fn expanded_cursor(&self, at: usize) -> usize {
        if self.pastes.is_empty() {
            return at;
        }
        let marker = self.markers(at);
        at + self
            .pastes
            .iter()
            .take_while(|p| p.marker < marker)
            .map(Paste::extra)
            .sum::<usize>()
    }

    pub(super) fn expanded(&self) -> String {
        if self.pastes.is_empty() {
            return self.text.clone();
        }
        let mut result = String::with_capacity(self.expanded_len());
        let mut pastes = self.pastes.iter().peekable();
        let mut start = 0;
        for (marker, (at, _)) in self.text.match_indices(MARKER).enumerate() {
            if let Some(paste) = pastes.next_if(|p| p.marker == marker) {
                result.push_str(&self.text[start..at]);
                result.push_str(&paste.text);
                start = at + MARKER.len_utf8();
            }
        }
        result.push_str(&self.text[start..]);
        result
    }

    pub(super) fn labels(&self, chips: bool) -> Vec<String> {
        let mut pastes = self.pastes.iter().peekable();
        let mut files = self.attachments.iter().enumerate();
        (0..self.attachments.len() + self.pastes.len())
            .map(|marker| {
                if let Some(paste) = pastes.next_if(|p| p.marker == marker) {
                    if chips {
                        format!(" {} ", paste.label)
                    } else {
                        paste.label.clone()
                    }
                } else {
                    let (index, file) = files.next().unwrap();
                    if chips {
                        file.chip()
                    } else {
                        file.label(index + 1)
                    }
                }
            })
            .collect()
    }

    pub(super) fn preview(&self, end: usize) -> String {
        let mut labels = self.labels(false).into_iter();
        let mut parts = self.text[..end].split(MARKER);
        let mut result = parts.next().unwrap().to_owned();
        for part in parts {
            result.push_str(&labels.next().unwrap());
            result.push_str(part);
        }
        result
    }
}

impl Paste {
    fn extra(&self) -> usize {
        self.text.len() - MARKER.len_utf8()
    }
}
