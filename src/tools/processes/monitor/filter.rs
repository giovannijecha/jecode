use super::Source;
use crate::json::Value;

pub(super) struct Filter {
    pattern: Pattern,
    // None selects both streams.
    stream: Option<Source>,
}

enum Pattern {
    Contains(Vec<String>),
    Prefix(String),
}

impl Filter {
    pub(super) fn parse(notify: &Value) -> Result<Self, String> {
        let Value::Object(fields) = notify else {
            return Err("notify must be an object".into());
        };
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "contains" | "prefix" | "stream"))
        {
            return Err("notify accepts only contains, prefix and stream".into());
        }
        let pattern = match (fields.get("contains"), fields.get("prefix")) {
            (Some(value), None) => {
                let literals = value
                    .as_array()
                    .filter(|items| (1..=8).contains(&items.len()))
                    .ok_or("notify.contains must be an array of 1–8 strings")?;
                let mut terms = Vec::with_capacity(literals.len());
                for literal in literals {
                    let term = literal.as_str()
                        .filter(|s| s.len() <= 128 && !s.trim().is_empty() && !s.contains(char::is_control))
                        .ok_or("notify.contains requires nonblank strings of 1–128 bytes without control characters")?;
                    terms.push(term.to_ascii_lowercase());
                }
                Pattern::Contains(terms)
            }
            (None, Some(value)) => {
                let token = value
                    .as_str()
                    .filter(|s| {
                        (1..=64).contains(&s.len())
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    })
                    .ok_or(
                        "notify.prefix must be 1–64 ASCII letters, digits, underscores or hyphens",
                    )?;
                Pattern::Prefix(format!("{token} "))
            }
            _ => return Err("notify requires exactly one of contains or prefix".into()),
        };
        let stream = match fields.get("stream") {
            None if matches!(pattern, Pattern::Prefix(_)) => Some(Source::Stdout),
            None => None,
            Some(value) => match value.as_str() {
                Some("stdout") => Some(Source::Stdout),
                Some("stderr") => Some(Source::Stderr),
                Some("both") => None,
                _ => return Err("notify.stream must be stdout, stderr or both".into()),
            },
        };
        Ok(Self { pattern, stream })
    }

    pub(super) fn watches(&self, source: Source) -> bool {
        self.stream.is_none_or(|stream| stream == source)
    }

    pub(super) fn message(&self, line: &[u8]) -> Option<String> {
        let text = std::str::from_utf8(line).ok()?;
        let message = match &self.pattern {
            Pattern::Contains(terms) => {
                let folded = text.to_ascii_lowercase();
                terms
                    .iter()
                    .any(|term| folded.contains(term))
                    .then_some(text)?
            }
            Pattern::Prefix(prefix) => text.strip_prefix(prefix)?,
        };
        // Only the separator inserted between batch messages may start a line.
        let message = message.trim_matches(|c: char| c.is_whitespace() || c.is_control());
        (!message.is_empty()).then(|| message.replace(char::is_control, " "))
    }
}
