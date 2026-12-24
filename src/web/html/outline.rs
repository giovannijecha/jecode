use super::{line_break, scan::attribute};
use std::ops::Range;

pub(super) struct Selection {
    pub source: &'static str,
    pub text: String,
    start: usize,
    pub links: Range<usize>,
}

// Copy only the preview spans, leaving the full extraction in source order.
// A later landmark may still make an earlier one ambiguous.
#[derive(Default)]
pub(super) struct Outline<'a> {
    stack: Vec<&'a str>,
    invalid: bool,
    excluded_depth: Option<usize>,
    anchor_depth: Option<usize>,
    mains: usize,
    articles: usize,
    selection: Option<Selection>,
    open_depth: Option<usize>,
    inside: usize,
    outside: usize,
}

impl<'a> Outline<'a> {
    pub fn included(&self) -> bool {
        self.excluded_depth.is_none()
    }

    pub fn content(&mut self, text: &str) {
        if self.included() && self.anchor_depth.is_none() {
            let count = text.chars().filter(|ch| ch.is_alphanumeric()).count();
            if self.open_depth.is_some() {
                self.inside += count;
            } else {
                self.outside += count;
            }
        }
    }

    pub fn open(
        &mut self,
        name: &'a str,
        lower: &str,
        attrs: &str,
        text: &mut String,
        links: usize,
    ) {
        if matches!(
            lower,
            "area"
                | "base"
                | "br"
                | "col"
                | "embed"
                | "hr"
                | "img"
                | "input"
                | "link"
                | "meta"
                | "param"
                | "source"
                | "track"
                | "wbr"
        ) {
            return;
        }
        self.stack.push(name);
        let role = attribute(attrs, "role").unwrap_or("").trim();
        if self.excluded_depth.is_none()
            && (matches!(lower, "aside" | "nav" | "footer")
                || role.eq_ignore_ascii_case("navigation")
                || attribute(attrs, "hidden").is_some()
                || attribute(attrs, "aria-hidden").is_some_and(|s| s.eq_ignore_ascii_case("true")))
        {
            self.excluded_depth = Some(self.stack.len());
            if self.open_depth.is_some()
                && let Some(s) = &mut self.selection
            {
                line_break(text);
                s.text.push_str(&text[s.start..]);
            }
        }
        // Article link labels belong in the preview, but are not prose.
        if lower == "a" && self.mains == 0 && self.open_depth.is_some() {
            self.anchor_depth = Some(self.stack.len());
        }
        if !self.included() {
            return;
        }
        let source = if lower == "main" || role.eq_ignore_ascii_case("main") {
            self.mains += 1;
            "main"
        } else if lower == "article" && self.mains == 0 {
            self.articles += 1;
            "article"
        } else {
            return;
        };
        if self.open_depth.is_some() {
            self.invalid = true;
            return;
        }
        line_break(text);
        self.open_depth = Some(self.stack.len());
        self.outside += self.inside;
        self.inside = 0;
        self.selection = Some(Selection {
            source,
            text: String::new(),
            start: text.len(),
            links: links..links,
        });
    }

    pub fn close(&mut self, name: &str, text: &mut String, links: usize) {
        while let Some(open) = self.stack.pop() {
            let depth = self.stack.len() + 1;
            if self.excluded_depth == Some(depth) {
                self.excluded_depth = None;
                if self.open_depth.is_some()
                    && let Some(s) = &mut self.selection
                {
                    line_break(text);
                    s.start = text.len();
                }
            }
            if self.anchor_depth == Some(depth) {
                self.anchor_depth = None;
            }
            let matched = open.eq_ignore_ascii_case(name);
            if self.open_depth == Some(depth) {
                self.invalid |= !matched;
                self.open_depth = None;
                line_break(text);
                if let Some(selection) = &mut self.selection {
                    selection.text.push_str(&text[selection.start..]);
                    selection.text.truncate(selection.text.trim_end().len());
                    selection.links.end = links;
                }
            }
            if matched {
                return;
            }
            if !optional_end(open) {
                break;
            }
        }
        self.invalid = true;
    }

    pub fn finish(self) -> Option<Selection> {
        // Article cards on indexes aren't a safe substitute for the page.
        // Count anchor labels in an explicit main index, not as article prose.
        if self.invalid
            || self.open_depth.is_some()
            || self.mains > 1
            || self.inside == 0
            || (self.mains == 0 && (self.articles != 1 || self.inside < self.outside))
            || self.stack.iter().any(|name| !optional_end(name))
        {
            return None;
        }
        self.selection
    }
}

fn optional_end(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "html"
            | "head"
            | "body"
            | "p"
            | "li"
            | "dt"
            | "dd"
            | "option"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "th"
            | "td"
    )
}
