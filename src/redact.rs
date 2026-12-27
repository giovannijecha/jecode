use crate::json::Value;
use std::borrow::Cow;
use std::ops::Range;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static REVISION: AtomicU64 = AtomicU64::new(1);

/// Monotonic counter bumped whenever any redactor acquires a new secret or source.
pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

/// Every backend credential environment variable owned by Jecode.
pub(crate) const CREDENTIAL_ENV: &[&str] = &[
    "OPENROUTER_API_KEY",
    "JECODE_OPENAI_API_KEY",
    "JECODE_OPENAI_ACCESS_TOKEN",
    "JECODE_ANTHROPIC_API_KEY",
    "JECODE_ANTHROPIC_ACCESS_TOKEN",
];

/// Prevent backend credentials from reaching child tools and native helpers.
pub(crate) fn isolate_environment(command: &mut Command) -> &mut Command {
    for name in CREDENTIAL_ENV {
        command.env_remove(name);
    }
    command
}

type Secrets = Arc<Mutex<Vec<(String, String)>>>;

// No Debug implementation: this value owns a credential.
#[derive(Clone)]
pub struct Redactor {
    sources: Vec<Secrets>,
}

impl Redactor {
    fn secrets(&self) -> Vec<(String, String)> {
        let mut secrets: Vec<_> = self
            .sources
            .iter()
            .flat_map(|source| source.lock().unwrap().clone())
            .filter(|(raw, _)| !raw.is_empty())
            .collect();
        secrets.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
        secrets.dedup();
        secrets
    }

    pub(crate) fn boundary_overlap(&self) -> Option<usize> {
        let patterns = self.byte_patterns();
        (!patterns.is_empty()).then(|| patterns.overlap())
    }

    pub(crate) fn byte_window(&self, bytes: &[u8], start: usize, end: usize) -> Vec<u8> {
        self.byte_patterns().window(bytes, start..end)
    }

    pub fn empty() -> Self {
        Self {
            sources: vec![Arc::new(Mutex::new(vec![]))],
        }
    }

    pub fn byte_prefix(&self, bytes: &[u8], finish: bool) -> (usize, Vec<u8>) {
        let (consumed, _, result) = self
            .byte_patterns()
            .prefix_with_rewind(bytes, finish, 0, false);
        (consumed, result)
    }

    pub(crate) fn byte_patterns(&self) -> BytePatterns {
        BytePatterns::new(
            self.secrets()
                .into_iter()
                .flat_map(|(raw, escaped)| [raw.into_bytes(), escaped.into_bytes()])
                .map(|bytes| Pattern { bytes, wide: false })
                .collect(),
        )
    }

    /// Process streams are unlabeled: recognize both UTF-8 and UTF-16LE
    /// sequences without guessing the stream's encoding or transcoding it.
    pub(crate) fn output_byte_patterns(&self) -> BytePatterns {
        let utf8 = self.byte_patterns();
        let wide = utf8.utf16le();
        let mut entries = utf8.entries;
        entries.extend(wide.entries);
        BytePatterns::new(entries)
    }
}

pub(crate) const BYTE_MARKER: &str = "[redacted]";

struct Pattern {
    bytes: Vec<u8>,
    wide: bool,
}

/// One snapshot for both boundary detection and masking, even during renewal.
pub(crate) struct BytePatterns {
    entries: Vec<Pattern>,
    overlap: usize,
}

impl BytePatterns {
    fn new(mut entries: Vec<Pattern>) -> Self {
        entries.sort_by_key(|pattern| std::cmp::Reverse(pattern.bytes.len()));
        let overlap = entries.first().map_or(0, |pattern| pattern.bytes.len() - 1);
        Self { entries, overlap }
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn overlap(&self) -> usize {
        self.overlap
    }

    /// Convert a UTF-8 snapshot to a saved stream's explicit byte encoding.
    pub(crate) fn encoded(&self, encode: impl Fn(&str) -> Option<Vec<u8>>) -> Self {
        self.reencode(encode, false)
    }

    pub(crate) fn utf16le(&self) -> Self {
        self.reencode(|text| Some(utf16le_bytes(text).collect()), true)
    }

    fn reencode(&self, encode: impl Fn(&str) -> Option<Vec<u8>>, wide: bool) -> Self {
        Self::new(
            self.entries
                .iter()
                .filter_map(|pattern| encode(std::str::from_utf8(&pattern.bytes).unwrap()))
                .map(|bytes| Pattern { bytes, wide })
                .collect(),
        )
    }

    pub(crate) fn context(&self, window: Range<u64>, length: u64) -> Range<u64> {
        let overlap = self.overlap as u64;
        window.start.saturating_sub(overlap)..window.end.saturating_add(overlap).min(length)
    }

    /// Match against the context, not a clipped window. Merge overlapping
    /// matches so none of their bytes can be returned as literal text.
    pub(crate) fn spans<'a>(
        &'a self,
        bytes: &'a [u8],
        window: Range<usize>,
        alignment: usize,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let first = window.start.saturating_sub(self.overlap) / alignment * alignment;
        let end = if self.is_empty() || window.is_empty() {
            first
        } else {
            window.end
        };
        let mut matches = (first..end)
            .step_by(alignment)
            .filter_map(move |start| {
                let pattern = self
                    .entries
                    .iter()
                    .find(|p| bytes[start..].starts_with(&p.bytes))?;
                let end = start + pattern.bytes.len();
                (end > window.start).then_some(start..end)
            })
            .peekable();
        std::iter::from_fn(move || {
            let mut range = matches.next()?;
            while matches.peek().is_some_and(|next| next.start < range.end) {
                range.end = range.end.max(matches.next().unwrap().end);
            }
            Some(range)
        })
    }

    /// A match that began before the UTF-8 window is omitted; its marker
    /// belongs to the preceding window, not to the continuation.
    pub(crate) fn window(&self, bytes: &[u8], window: Range<usize>) -> Vec<u8> {
        let mut result = Vec::new();
        let mut index = window.start;
        for span in self.spans(bytes, window.clone(), 1) {
            if span.start >= index {
                result.extend_from_slice(&bytes[index..span.start]);
                result.extend_from_slice(BYTE_MARKER.as_bytes());
            }
            index = span.end.min(window.end);
        }
        result.extend_from_slice(&bytes[index..window.end]);
        result
    }

    /// Bytes before `published` provide context only. Mask a match crossing
    /// that boundary without repeating any previously published bytes.
    /// Returns `(consumed, rewind, output)` where `rewind > 0` means a newly
    /// added secret began `rewind` bytes before `published` so callers writing
    /// to a seekable file can overwrite that plaintext prefix on disk.
    pub fn prefix_with_rewind(
        &self,
        bytes: &[u8],
        finish: bool,
        published: usize,
        odd_start: bool,
    ) -> (usize, usize, Vec<u8>) {
        let patterns = &self.entries;
        let aligned = |p: &Pattern, start: usize| !p.wide || start.is_multiple_of(2) != odd_start;
        // Hold back only a trailing fragment that could still start a secret,
        // so live readers see every byte that can no longer be masked.
        let hold = if finish {
            0
        } else {
            (1..=bytes.len().min(self.overlap()))
                .rev()
                .find(|&length| {
                    let start = bytes.len() - length;
                    let suffix = &bytes[start..];
                    patterns.iter().any(|p| {
                        aligned(p, start) && p.bytes.len() > length && p.bytes.starts_with(suffix)
                    })
                })
                .unwrap_or(0)
        };
        let safe = bytes.len() - hold;
        let mut consumed = 0;
        let mut rewind = 0;
        let mut result = Vec::new();
        while consumed < safe {
            if let Some(pattern) = patterns.iter().find(|p| {
                aligned(p, consumed)
                    && consumed + p.bytes.len() > published
                    && bytes[consumed..].starts_with(&p.bytes)
            }) {
                if consumed < published && rewind == 0 {
                    rewind = published - consumed;
                }
                consumed += pattern.bytes.len();
                if pattern.wide {
                    result.extend(utf16le_bytes(BYTE_MARKER));
                } else {
                    result.extend_from_slice(BYTE_MARKER.as_bytes());
                }
            } else {
                if consumed >= published {
                    result.push(bytes[consumed]);
                }
                consumed += 1;
            }
        }
        (consumed, rewind, result)
    }
}

pub(crate) fn utf16le_bytes(text: &str) -> impl Iterator<Item = u8> + '_ {
    text.encode_utf16().flat_map(u16::to_le_bytes)
}

impl Redactor {
    pub fn new(secret: String) -> Self {
        let redactor = Self::empty();
        redactor.add_secret(secret);
        redactor
    }

    /// Existing clones and consumers also mask tokens added after renewal.
    pub fn add_secret(&self, secret: String) {
        if secret.is_empty() {
            return;
        }
        let encoded = Value::string(&secret).encode();
        let entry = (secret, encoded[1..encoded.len() - 1].into());
        let mut secrets = self.sources[0].lock().unwrap();
        if !secrets.contains(&entry) {
            secrets.push(entry);
            REVISION.fetch_add(1, Ordering::Release);
        }
    }

    pub(crate) fn register_environment(&self) {
        for name in CREDENTIAL_ENV {
            if let Ok(value) = std::env::var(name) {
                let trimmed = value.trim();
                if trimmed != value {
                    self.add_secret(trimmed.to_owned());
                }
                self.add_secret(value);
            }
        }
    }

    pub fn text(&self, text: &str) -> String {
        mask(text, &self.secrets())
    }

    pub fn include(&mut self, other: Self) {
        let mut added = false;
        for source in other.sources {
            if !self.sources.iter().any(|saved| Arc::ptr_eq(saved, &source)) {
                self.sources.push(source);
                added = true;
            }
        }
        if added {
            REVISION.fetch_add(1, Ordering::Release);
        }
    }

    pub fn text_cursor(&self, text: &str, cursor: usize) -> (String, usize) {
        let mut text = text.to_string();
        let mut cursor = cursor;
        for (secret, escaped) in &self.secrets() {
            for pattern in [secret, escaped] {
                let matches: Vec<_> = text
                    .match_indices(pattern)
                    .map(|(start, _)| start)
                    .collect();
                for start in matches.into_iter().rev() {
                    let end = start + pattern.len();
                    if cursor >= end {
                        cursor = cursor - pattern.len() + "[redacted]".len();
                    } else if cursor > start {
                        cursor = start + "[redacted]".len();
                    }
                    text.replace_range(start..end, "[redacted]");
                }
            }
        }
        (text, cursor)
    }

    /// Reads the secrets once for the whole tree; large tool results hold
    /// thousands of strings.
    pub fn value(&self, value: &Value) -> Value {
        let secrets = self.secrets();
        if secrets.is_empty() {
            return value.clone();
        }
        mask_value(value, &secrets)
    }

    /// Masks an outbound conversation from one credential snapshot. Borrow
    /// the original request when nothing matches so replay need not copy it.
    pub(crate) fn values<'a>(&self, values: &'a [Value]) -> Cow<'a, [Value]> {
        let secrets = self.secrets();
        if secrets.is_empty() || !values.iter().any(|value| contains_secret(value, &secrets)) {
            return Cow::Borrowed(values);
        }
        Cow::Owned(
            values
                .iter()
                .map(|value| mask_value(value, &secrets))
                .collect(),
        )
    }
}

fn contains_secret(value: &Value, secrets: &[(String, String)]) -> bool {
    let matches = |text: &str| {
        secrets
            .iter()
            .any(|(raw, escaped)| text.contains(raw) || text.contains(escaped))
    };
    match value {
        Value::String(text) => matches(text),
        Value::Array(values) => values.iter().any(|value| contains_secret(value, secrets)),
        Value::Object(entries) => entries
            .iter()
            .any(|(key, value)| matches(key) || contains_secret(value, secrets)),
        _ => false,
    }
}

fn mask(text: &str, secrets: &[(String, String)]) -> String {
    let mut text = text.to_string();
    for (secret, escaped) in secrets {
        for pattern in [secret, escaped] {
            if text.contains(pattern.as_str()) {
                text = text.replace(pattern.as_str(), "[redacted]");
            }
        }
    }
    text
}

fn mask_value(value: &Value, secrets: &[(String, String)]) -> Value {
    match value {
        Value::String(text) => Value::string(mask(text, secrets)),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| mask_value(value, secrets))
                .collect(),
        ),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (mask(key, secrets), mask_value(value, secrets)))
                .collect(),
        ),
        value => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn renewal_is_visible_to_registered_consumers_and_keeps_old_tokens_masked() {
        let account = Redactor::new("fixture-access-old".into());
        let mut agent = Redactor::empty();
        agent.include(account.clone());
        let persisted = agent.clone();
        account.add_secret("fixture-access-new".into());
        account.add_secret("fixture-refresh-token".into());
        assert_eq!(
            persisted.text("fixture-access-old fixture-access-new fixture-refresh-token"),
            "[redacted] [redacted] [redacted]"
        );
        assert_eq!(
            persisted.byte_prefix(b"fixture-access-ne", false),
            (0, vec![])
        );
        assert_eq!(
            Redactor::empty().text("fixture-access-new"),
            "fixture-access-new"
        );
    }

    #[test]
    fn masks_nested_and_json_encoded_credentials_without_changing_other_data() {
        let key = "fixture-quote\"and\\slash";
        let payload = Value::object([
            ("stdout", Value::string(key)),
            ("exit_code", Value::number(0)),
        ]);
        let message = Value::object([("content", Value::string(payload.encode()))]);
        let redacted = Redactor::new(key.into()).value(&message);
        let decoded =
            json::parse(redacted.get("content").and_then(Value::as_str).unwrap()).unwrap();
        assert_eq!(
            decoded.get("stdout").and_then(Value::as_str),
            Some("[redacted]")
        );
        assert_eq!(decoded.get("exit_code"), Some(&Value::number(0)));
    }
}
