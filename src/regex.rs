//! A small state-based regular-expression engine for `grep`: POSIX basic and
//! extended syntax, fixed strings, and the common GNU and Perl shorthands
//! (`\d`, `\w`, `\s`, `\b`, `\<`, `\>`). Matches are leftmost-longest.

#[path = "regex/nfa.rs"]
mod nfa;

#[path = "regex/parser.rs"]
mod parser;

pub(crate) struct Regex {
    machine: nfa::Machine,
    case: Case,
}

#[derive(Clone, Copy)]
enum Case {
    Sensitive,
    Ascii,
    Unicode,
}

#[cfg(test)]
#[path = "regex/tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Syntax {
    Basic,
    Extended,
    Fixed,
}

/// Where a match must begin and end: anywhere, on word edges (`-w`) or across
/// the whole line (`-x`).
#[derive(Clone, Copy)]
pub(crate) enum Edges {
    Any,
    Word,
    Line,
}

enum Node {
    Char(char),
    Any,
    Class(Class),
    Start,
    End,
    Boundary(Boundary),
    Sequence(Vec<Node>),
    Alternatives(Vec<Node>),
    Repeat(Box<Node>, usize, Option<usize>),
}

#[derive(Clone, Copy)]
enum Boundary {
    Word(bool),
    Start,
    End,
    /// The edges of a `-w` match, which may itself start or end with a
    /// non-word character, unlike `\b`.
    NoWordBefore,
    NoWordAfter,
}

#[derive(Clone)]
struct Class {
    negated: bool,
    items: Vec<Item>,
}

#[derive(Clone)]
enum Item {
    Range(char, char),
    Named(fn(char) -> bool, bool),
}

impl Regex {
    /// Compiles patterns of which any may match. Each is parsed on its own, so
    /// its anchors and groups cannot reach into another.
    pub(crate) fn new(
        patterns: &[&str],
        syntax: Syntax,
        edges: Edges,
        insensitive: bool,
    ) -> Result<Self, String> {
        let mut options = patterns
            .iter()
            .map(|pattern| match syntax {
                Syntax::Fixed => Ok(Node::Sequence(pattern.chars().map(Node::Char).collect())),
                _ => parser::parse(pattern, syntax == Syntax::Basic),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let root = if options.len() == 1 {
            options.remove(0)
        } else {
            Node::Alternatives(options)
        };
        let root = match edges {
            Edges::Any => root,
            Edges::Line => Node::Sequence(vec![Node::Start, root, Node::End]),
            Edges::Word => Node::Sequence(vec![
                Node::Boundary(Boundary::NoWordBefore),
                root,
                Node::Boundary(Boundary::NoWordAfter),
            ]),
        };
        Ok(Self {
            machine: nfa::Machine::compile(&root)?,
            case: if insensitive {
                Case::Unicode
            } else {
                Case::Sensitive
            },
        })
    }

    /// Discovery folds ASCII only, unlike grep -i.
    pub(crate) fn for_search(query: &str, sensitive: bool) -> Result<Self, String> {
        let mut regex = Self::new(&[query], Syntax::Extended, Edges::Any, false)?;
        if !sensitive {
            regex.case = Case::Ascii;
        }
        Ok(regex)
    }

    /// The first match in `text` at or after byte `from`, as a byte range.
    pub(crate) fn find(&self, text: &[u8], from: usize) -> Option<(usize, usize)> {
        self.machine.find(text, from, self.case)
    }
}

/// The byte after one character of `text` at `at`, to step past an empty match.
pub(crate) fn step(text: &[u8], at: usize) -> usize {
    at + decode(text, at).map_or(1, |(_, length)| length)
}

/// The test of a POSIX character class such as `alpha`, for path and regex patterns.
pub(crate) fn named_class(name: &str) -> Option<fn(char) -> bool> {
    Some(match name {
        "alpha" => char::is_alphabetic,
        "digit" => |ch| ch.is_ascii_digit(),
        "alnum" => char::is_alphanumeric,
        "space" => char::is_whitespace,
        "upper" => char::is_uppercase,
        "lower" => char::is_lowercase,
        "punct" => |ch| ch.is_ascii_punctuation(),
        "xdigit" => |ch| ch.is_ascii_hexdigit(),
        "blank" => |ch| ch == ' ' || ch == '\t',
        "cntrl" => char::is_control,
        "print" => |ch| !ch.is_control(),
        "graph" => |ch| !ch.is_control() && !ch.is_whitespace(),
        _ => return None,
    })
}

/// The character at byte `at` and its length. A byte that is not valid UTF-8
/// reads as one U+FFFD, so lines in any encoding stay searchable.
fn decode(text: &[u8], at: usize) -> Option<(char, usize)> {
    let first = *text.get(at)?;
    if first.is_ascii() {
        return Some((first as char, 1));
    }
    let length = match first {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    };
    let decoded = text
        .get(at..at + length)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| text.chars().next());
    Some(decoded.map_or((char::REPLACEMENT_CHARACTER, 1), |ch| (ch, length)))
}

/// The character ending at byte `at`.
fn previous(text: &[u8], at: usize) -> Option<char> {
    (1..=at.min(4))
        .rev()
        .find_map(|length| decode(text, at - length).filter(|(_, found)| *found == length))
        .map(|(ch, _)| ch)
}

fn word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}
