#[path = "html/outline.rs"]
mod outline;
#[path = "html/scan.rs"]
mod scan;

use super::url::Url;
use outline::{Outline, Selection};
use scan::{Scanner, Token, attribute};
use std::collections::HashSet;

pub(super) struct Document {
    pub title: Option<String>,
    pub text: String,
    pub links: Vec<String>,
    selection: Option<Selection>,
}

impl Document {
    // The full priority region, before the fetch response's byte limit.
    pub fn preview(&self) -> &str {
        self.selection
            .as_ref()
            .map_or(&self.text, |s| &self.text[s.text.clone()])
    }

    pub fn preview_source(&self) -> &'static str {
        self.selection.as_ref().map_or("full", |s| s.source)
    }
}

pub(super) fn extract(source: &str, base: &Url) -> Document {
    extract_html(source, base, true)
}

pub(super) fn extract_prefix(source: &str, base: &Url) -> Document {
    // Even a closed landmark may have a sibling beyond the extraction cap.
    extract_html(source, base, false)
}

fn extract_html(source: &str, base: &Url, complete: bool) -> Document {
    let mut text = String::new();
    let mut title = String::new();
    let mut svg_depth = 0usize;
    let mut code = false;
    let mut hrefs = Vec::new();
    let mut page_base = None;
    let mut outline = Outline::default();
    let mut scanner = Scanner::new(source);
    while let Some(token) = scanner.next() {
        let (tag, attrs, closing) = match token {
            Token::Text(fragment) => {
                if svg_depth == 0 {
                    let decoded = decode(fragment);
                    outline.content(&decoded);
                    append_text(&decoded, &mut text, code);
                }
                continue;
            }
            Token::Tag {
                name,
                attrs,
                closing,
            } => (name, attrs, closing),
        };
        let name = tag.to_ascii_lowercase();
        if name == "svg" {
            if closing {
                svg_depth = svg_depth.saturating_sub(1);
            } else if !attrs.trim_end().ends_with('/') {
                svg_depth += 1;
            }
            continue;
        }
        if !closing && matches!(name.as_str(), "script" | "style") {
            if svg_depth == 0 || !attrs.trim_end().ends_with('/') {
                scanner.raw_text(tag);
            }
            continue;
        }
        if svg_depth != 0 {
            continue;
        }
        // In HTML these elements contain text, never live tags such as base or a.
        if !closing && matches!(name.as_str(), "title" | "textarea") {
            let decoded = decode(scanner.raw_text(tag));
            if name == "title" {
                title.push_str(&decoded);
            } else {
                outline.content(&decoded);
                append_text(&decoded, &mut text, code);
            }
            continue;
        }
        if closing {
            if name == "pre" && code {
                text.push_str("\n```\n");
                code = false;
            }
            if matches!(
                name.as_str(),
                "p" | "div"
                    | "section"
                    | "article"
                    | "li"
                    | "tr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
            ) {
                line_break(&mut text);
            }
            outline.close(tag, &mut text, hrefs.len());
            continue;
        }
        outline.open(tag, &name, attrs, &mut text, hrefs.len());
        if let Some(level) = name
            .strip_prefix('h')
            .and_then(|value| value.parse::<usize>().ok())
        {
            if (1..=6).contains(&level) {
                line_break(&mut text);
                text.push_str(&"#".repeat(level));
                text.push(' ');
            }
        } else if name == "pre" {
            line_break(&mut text);
            text.push_str("```\n");
            code = true;
        } else if name == "br" {
            line_break(&mut text);
        } else if name == "li" {
            line_break(&mut text);
            text.push_str("- ");
        } else if matches!(name.as_str(), "p" | "div" | "section" | "article" | "tr") {
            line_break(&mut text);
        } else if matches!(name.as_str(), "td" | "th") && !text.ends_with('\n') && !text.is_empty()
        {
            text.push_str(" | ");
        }
        if name == "a"
            && let Some(href) = attribute(attrs, "href")
        {
            hrefs.push(href);
        } else if name == "base"
            && page_base.is_none()
            && let Some(href) = attribute(attrs, "href")
        {
            page_base = base.resolve(&decode(href));
        }
    }
    let selection = if complete && scanner.complete && svg_depth == 0 {
        outline.finish()
    } else {
        None
    };
    // Resolve only after seeing the first usable base, even for earlier links.
    // Deduplicate after prioritizing so a menu cannot claim a body link first.
    let base = page_base.as_ref().unwrap_or(base);
    let priority = selection.as_ref().map_or(0..0, |s| s.links.clone());
    let mut links = Vec::new();
    let mut seen = HashSet::new();
    for href in hrefs[priority.clone()]
        .iter()
        .chain(&hrefs[..priority.start])
        .chain(&hrefs[priority.end..])
    {
        if let Some(url) = base.resolve(&decode(href))
            && seen.insert(url.value.clone())
        {
            links.push(url.value);
        }
    }
    text.truncate(text.trim_end().len());
    Document {
        title: (!title.trim().is_empty()).then(|| title.trim().to_string()),
        text,
        links,
        selection,
    }
}

fn append_text(decoded: &str, text: &mut String, code: bool) {
    if code {
        text.push_str(decoded);
        return;
    }
    for ch in decoded.chars() {
        if ch.is_whitespace() {
            if !text.ends_with([' ', '\n']) && !text.is_empty() {
                text.push(' ');
            }
        } else {
            text.push(ch);
        }
    }
}

fn line_break(text: &mut String) {
    while text.ends_with(' ') {
        text.pop();
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}

fn decode(input: &str) -> String {
    let mut output = String::new();
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(end) = rest.bytes().take(13).position(|b| b == b';') else {
            output.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            value if value.starts_with("#x") => u32::from_str_radix(&value[2..], 16)
                .ok()
                .and_then(char::from_u32),
            value if value.starts_with('#') => value[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(ch) = decoded {
            output.push(ch);
        } else {
            output.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
#[path = "tests/html.rs"]
mod tests;
