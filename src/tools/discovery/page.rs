use super::{
    text::Line,
    walk::{ERROR_BYTES, Entry, Walk},
};
use crate::{
    json::Value,
    tools::{OUTPUT_LIMIT, optional_number},
};

const RESULT_BYTES: usize = 48 * 1024;
// Fixed keys, counters, pagination metadata and separators between diagnostics.
const METADATA_BYTES: usize = 1024;

pub(super) struct Page {
    rows: Vec<Value>,
    offset: usize,
    limit: usize,
    seen: usize,
    returned: usize,
    remaining: usize,
    more: bool,
}

impl Page {
    pub fn new(
        arguments: &Value,
        default: usize,
        maximum: usize,
        walk: &Walk<'_>,
    ) -> Result<Self, String> {
        // Reserve the scope before grouping hits. Refitting a whole block at
        // the end could shorten every hit instead of paging the last ones.
        let scope = Value::string(&walk.scope).encode().len();
        // A named stream's sole diagnostic repeats its reference. If that
        // alone exceeds the error budget, only the error count is returned.
        let errors = if walk.named_file() && scope > ERROR_BYTES {
            0
        } else {
            ERROR_BYTES
        };
        let remaining = OUTPUT_LIMIT.saturating_sub(scope + errors + METADATA_BYTES);
        Ok(Self {
            rows: Vec::new(),
            offset: optional_number(arguments, "offset", 1, 1, usize::MAX)?,
            limit: crate::tools::page_limit(arguments, "limit", default, maximum)?,
            seen: 0,
            returned: 0,
            remaining: remaining.min(RESULT_BYTES),
            more: false,
        })
    }

    // Offsets and limits count hits, not context lines or blocks.
    fn requested(&mut self) -> bool {
        self.seen = self.seen.saturating_add(1);
        if self.returned == self.limit {
            self.more = true;
        }
        self.seen >= self.offset && !self.more
    }

    pub(super) fn offer_entry(&mut self, walk: &Walk<'_>, entry: &Entry) -> bool {
        if !self.requested() {
            return !self.more;
        }
        let mut fields = std::collections::BTreeMap::from([
            (
                "path".into(),
                Value::string(walk.result_path(&entry.relative)),
            ),
            ("type".into(), Value::string(entry.kind)),
        ]);
        if entry.depth != 1 {
            fields.insert("depth".into(), Value::number(entry.depth));
        }
        if entry.kind == "file" {
            fields.insert("size".into(), Value::number(entry.size));
        }
        self.push_row(Value::Object(fields))
    }

    fn push_row(&mut self, mut row: Value) -> bool {
        let mut size = row.encode().len() + usize::from(!self.rows.is_empty());
        if size > self.remaining {
            if !self.rows.is_empty() {
                self.more = true;
                return false;
            }
            // Make progress even if the first window needs shorter previews.
            size = fit(&mut row, size, self.remaining);
        }
        self.remaining = self.remaining.saturating_sub(size);
        self.rows.push(row);
        self.returned += 1;
        true
    }

    pub(super) fn offer_match(
        &mut self,
        path: &str,
        window: &mut [Line],
        hit: usize,
        mask: impl FnOnce(&mut [Line]) -> Result<(), String>,
    ) -> Result<bool, String> {
        if !self.requested() {
            return Ok(!self.more);
        }
        if let Err(error) = mask(window) {
            self.seen = self.seen.saturating_sub(1);
            return Err(error);
        }
        if let Some(Value::Object(block)) = self.rows.last_mut()
            && block.get("path").and_then(Value::as_str) == Some(path)
            && let Some(Value::Array(lines)) = block.get_mut("lines")
            && let Some(end) = lines
                .last()
                .and_then(|line| line.get("line"))
                .and_then(Value::as_usize)
            && window[0].number <= end + 1
        {
            let overlap = end + 1 - window[0].number;
            if !extend_block(lines, window, hit, overlap, &mut self.remaining) {
                self.more = true;
                return Ok(false);
            }
            self.returned += 1;
            return Ok(true);
        }
        let lines = window
            .iter()
            .enumerate()
            .map(|(i, line)| line.value(i == hit))
            .collect();
        Ok(self.push_row(Value::object([
            ("path", Value::string(path)),
            ("lines", Value::Array(lines)),
        ])))
    }

    pub fn finish(self, walk: Walk<'_>, files_searched: Option<usize>) -> Result<Value, String> {
        let (key, count_key) = if files_searched.is_some() {
            ("blocks", "matches_returned")
        } else {
            ("entries", "entries_returned")
        };
        let errors_truncated = walk.errors_count > walk.errors.len();
        let mut fields = std::collections::BTreeMap::from([
            ("path".into(), Value::string(walk.scope)),
            (
                "complete".into(),
                Value::Bool(!self.more && walk.errors_count == 0),
            ),
            ("skipped".into(), walk.skipped.value()),
            ("errors_count".into(), Value::number(walk.errors_count)),
            (key.into(), Value::Array(self.rows)),
            (count_key.into(), Value::number(self.returned)),
            ("offset".into(), Value::number(self.offset)),
            (
                "next_offset".into(),
                if self.more {
                    Value::number(self.offset.saturating_add(self.returned))
                } else {
                    Value::Null
                },
            ),
            ("truncated".into(), Value::Bool(self.more)),
        ]);
        if walk.errors_count > 0 {
            fields.insert("errors".into(), Value::Array(walk.errors));
        }
        if errors_truncated {
            fields.insert("errors_truncated".into(), Value::Bool(true));
        }
        if let Some(count) = files_searched {
            fields.insert("files_searched".into(), Value::number(count));
        }
        let result = Value::Object(fields);
        if result.encode().len() > OUTPUT_LIMIT {
            return Err("Discovery paths are too long for one page; use a shorter path".into());
        }
        Ok(result)
    }
}

/// Commit the promotion and trailing lines together. If they don't fit, the
/// next page's hit must remain plain context here.
fn extend_block(
    lines: &mut Vec<Value>,
    window: &[Line],
    hit: usize,
    overlap: usize,
    remaining: &mut usize,
) -> bool {
    let mut available = *remaining;
    let mut extra = Vec::with_capacity(window.len() - overlap);
    for (i, line) in window.iter().enumerate().skip(overlap) {
        let line = line.value(i == hit);
        let size = line.encode().len() + 1;
        if size > available {
            return false;
        }
        available -= size;
        extra.push(line);
    }
    if hit < overlap {
        let index = lines.len() - overlap + hit;
        let context = &mut lines[index];
        if context.get("text_truncated").is_some() {
            // Clipping may have hidden the match. Restore the original preview.
            let restored = window[hit].value(true);
            let size = restored.encode().len();
            available += context.encode().len();
            if size > available {
                return false;
            }
            available -= size;
            *context = restored;
        } else if let Value::Object(fields) = context {
            // Only the offset changes. Don't copy and encode the text twice.
            let offset = window[hit].match_byte.unwrap().to_string();
            let size = r#","byte_offset":"#.len() + offset.len();
            if size > available {
                return false;
            }
            available -= size;
            fields.insert("byte_offset".into(), Value::Number(offset));
        }
    }
    lines.extend(extra);
    *remaining = available;
    true
}

/// Only shorten context. Never drop paths, offsets or the matching preview.
fn fit(row: &mut Value, mut size: usize, budget: usize) -> usize {
    for limit in [512, 256, 128, 64, 32, 16] {
        let Value::Object(block) = row else { break };
        let Some(Value::Array(lines)) = block.get_mut("lines") else {
            break;
        };
        let mut shortened = false;
        for line in lines {
            if let Value::Object(fields) = line
                && !fields.contains_key("byte_offset")
                && let Some(Value::String(text)) = fields.get_mut("text")
                && text.len() > limit
            {
                shortened = true;
                text.truncate(text.floor_char_boundary(limit));
                fields.insert("text_truncated".into(), Value::Bool(true));
            }
        }
        if shortened {
            block.insert("clipped".into(), Value::Bool(true));
            size = row.encode().len();
            if size <= budget {
                break;
            }
        }
    }
    size
}
