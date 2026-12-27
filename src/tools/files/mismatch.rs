use super::excerpt;
use crate::{json::Value, redact::BytePatterns};

/// A rejected edit supplies bounded context, never a fuzzy replacement.
pub(super) fn bounded(content: &str, error: &str, limit: usize, patterns: &BytePatterns) -> Value {
    let end = if content.len() > limit {
        content.floor_char_boundary(limit / 2)
    } else {
        content.len()
    };
    let bytes = content.as_bytes();
    let mut result = receipt(
        content.len() as u64,
        error,
        excerpt::mask(bytes, 0..end, patterns),
        end == content.len(),
    );
    if end < content.len()
        && let Value::Object(fields) = &mut result
    {
        let start = content.ceil_char_boundary(content.len().saturating_sub(limit / 2));
        let tail = excerpt::mask(bytes, start..content.len(), patterns);
        fields.insert("current_tail".into(), Value::string(tail));
        fields.insert("current_tail_byte_offset".into(), Value::number(start));
    }
    result
}

pub(super) fn receipt(length: u64, error: &str, head: String, complete: bool) -> Value {
    Value::object([
        ("error", Value::string(error)),
        ("outcome", Value::string("not_started")),
        ("current_bytes", Value::number(length)),
        ("current_content", Value::string(head)),
        ("context_complete", Value::Bool(complete)),
        (
            "context_notice",
            Value::string(
                "Current file text without line-number prefixes; credentials may be masked. No replacement was applied. Use exact text; if the required section is absent, read the file before retrying.",
            ),
        ),
    ])
}

/// Exposes the first two exact matches in the view used for matching. The
/// original-file preview remains separate for batched edits.
pub(super) fn matches(
    result: &mut Value,
    source: &str,
    length: u64,
    offsets: [u64; 2],
    match_bytes: usize,
    patterns: &BytePatterns,
    mut read: impl FnMut(u64, usize) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let mut windows = Vec::with_capacity(2);
    for offset in offsets {
        let start = offset.saturating_sub(96);
        let end = start.saturating_add(256).min(length);
        let preview = excerpt::read_window(start..end, length, patterns, &mut read)?;
        let mut window = Value::object([
            ("offset", Value::number(offset)),
            ("excerpt_byte_offset", Value::number(preview.start)),
            ("text", Value::string(preview.text)),
        ]);
        let after = offset + match_bytes as u64;
        let after_end = after.saturating_add(96).min(length);
        if after_end > preview.end {
            let after = excerpt::read_window(after..after_end, length, patterns, &mut read)?;
            if let Value::Object(fields) = &mut window {
                fields.insert("after_byte_offset".into(), Value::number(after.start));
                fields.insert("after_text".into(), Value::string(after.text));
            }
        }
        windows.push(window);
    }
    if let Value::Object(fields) = result {
        fields.insert("match_context_source".into(), Value::string(source));
        fields.insert("match_context".into(), Value::Array(windows));
    }
    Ok(())
}
