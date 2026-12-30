//! Parses `$name` and `@path` references in user messages.
//! `@"path"` allows spaces or quotes with `\"` and `\\` escaped inside.

use crate::attachments::MARKER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sigil {
    Skill,
    File,
}

/// One reference in text: its byte range, sigil included, and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub sigil: Sigil,
    pub start: usize,
    pub end: usize,
    pub value: String,
}

/// Where a reference may start or end: the edge of the text, whitespace or an
/// attachment.
fn boundary(character: Option<char>) -> bool {
    character.is_none_or(|character| character.is_whitespace() || character == MARKER)
}

/// Prose punctuation after a reference that is not part of it.
fn trailing(character: char) -> bool {
    matches!(
        character,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '\'' | '"'
    )
}

fn skill_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
}

/// The reference starting at byte `start`, which holds a sigil at a boundary.
fn token(text: &str, start: usize, sigil: Sigil) -> Option<Token> {
    let rest = &text[start + 1..];
    match sigil {
        Sigil::Skill => {
            let length = rest
                .find(|character| !skill_character(character))
                .unwrap_or(rest.len());
            // Sentence punctuation may follow, but only before a boundary: `$5.00` is text.
            let tail = &rest[length..];
            let punctuation = tail
                .find(|character| !trailing(character))
                .unwrap_or(tail.len());
            boundary(tail[punctuation..].chars().next()).then(|| Token {
                sigil,
                start,
                end: start + 1 + length,
                value: rest[..length].into(),
            })
        }
        Sigil::File if rest.starts_with('"') => {
            let mut value = String::new();
            let mut escaped = false;
            for (offset, character) in rest.char_indices().skip(1) {
                match character {
                    '\n' | MARKER => return None,
                    _ if escaped => {
                        value.push(character);
                        escaped = false;
                    }
                    '\\' => escaped = true,
                    '"' => {
                        return Some(Token {
                            sigil,
                            start,
                            end: start + 2 + offset,
                            value,
                        });
                    }
                    _ => value.push(character),
                }
            }
            None
        }
        Sigil::File => {
            let mut length = rest
                .find(|character: char| boundary(Some(character)))
                .unwrap_or(rest.len());
            while let Some(last) = rest[..length].chars().next_back().filter(|c| trailing(*c)) {
                length -= last.len_utf8();
            }
            Some(Token {
                sigil,
                start,
                end: start + 1 + length,
                value: rest[..length].into(),
            })
        }
    }
}

/// Every reference in `text`, in order.
pub fn tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut from = 0;
    for (index, character) in text.char_indices() {
        if index < from {
            continue;
        }
        let sigil = match character {
            '$' => Sigil::Skill,
            '@' => Sigil::File,
            _ => continue,
        };
        if !boundary(text[..index].chars().next_back()) {
            continue;
        }
        if let Some(token) = token(text, index, sigil) {
            from = token.end;
            found.push(token);
        }
    }
    found
}
