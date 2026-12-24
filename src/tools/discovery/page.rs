use super::{text::Line, walk::Walk};
use crate::{json::Value, tools::optional_number};

const RESULT_BYTES: usize = 48 * 1024;

pub(crate) struct Page {
    rows: Vec<Value>,
    offset: usize,
    limit: usize,
    seen: usize,
    returned: usize,
    bytes: usize,
    more: bool,
}

impl Page {
    pub fn new(arguments: &Value, default: usize, maximum: usize) -> Result<Self, String> {
        Ok(Self {
            rows: Vec::new(),
            offset: optional_number(arguments, "offset", 1, 1, usize::MAX)?,
            limit: crate::tools::page_limit(arguments, "limit", default, maximum)?,
            seen: 0,
            returned: 0,
            bytes: 0,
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

    pub fn offer(&mut self, row: Value) -> bool {
        if !self.requested() {
            return !self.more;
        }
        self.push_row(row)
    }

    fn push_row(&mut self, mut row: Value) -> bool {
        let mut size = row.encode().len();
        if self.bytes.saturating_add(size) > RESULT_BYTES {
            if !self.rows.is_empty() {
                self.more = true;
                return false;
            }
            // A page always holds its first row, shortened if it must be.
            row = fit(row, RESULT_BYTES);
            size = row.encode().len();
        }
        self.bytes += size;
        self.rows.push(row);
        self.returned += 1;
        true
    }

    pub(super) fn offer_match(&mut self, path: &str, window: &[Line], hit: usize) -> bool {
        if !self.requested() {
            return !self.more;
        }
        // A clipped window already used this page's entire preview budget.
        if self
            .rows
            .last()
            .is_some_and(|row| row.get("clipped").is_some())
        {
            self.more = true;
            return false;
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
            // Only budget new lines and the offset on a promoted context line.
            // A hit off this page stays plain context, even if its text matches.
            let overlap = end + 1 - window[0].number;
            let extra: Vec<_> = window
                .iter()
                .enumerate()
                .skip(overlap)
                .map(|(i, line)| line.value(i == hit))
                .collect();
            let mut size = extra
                .iter()
                .map(|line| line.encode().len() + 1)
                .sum::<usize>();
            let promoted = (hit < overlap).then(|| {
                let index = lines.len() - overlap + hit;
                let line = window[hit].value(true);
                size += line.encode().len() - lines[index].encode().len();
                (index, line)
            });
            if self.bytes + size > RESULT_BYTES {
                self.more = true;
                return false;
            }
            if let Some((index, line)) = promoted {
                lines[index] = line;
            }
            lines.extend(extra);
            self.bytes += size;
            self.returned += 1;
            return true;
        }
        let lines = window
            .iter()
            .enumerate()
            .map(|(i, line)| line.value(i == hit))
            .collect();
        self.push_row(Value::object([
            ("path", Value::string(path)),
            ("lines", Value::Array(lines)),
        ]))
    }

    pub fn finish<const N: usize>(
        self,
        key: &str,
        walk: &Walk<'_>,
        extra: [(&str, Value); N],
    ) -> Result<Value, String> {
        let mut fields = std::collections::BTreeMap::from([
            ("path".into(), Value::string(&walk.scope)),
            ("complete".into(), Value::Bool(walk.errors_count == 0)),
            ("skipped".into(), walk.skipped.value()),
            ("errors".into(), Value::Array(walk.errors.clone())),
            ("errors_count".into(), Value::number(walk.errors_count)),
            (
                "errors_truncated".into(),
                Value::Bool(walk.errors_count > walk.errors.len()),
            ),
        ]);
        fields.extend(extra.into_iter().map(|(key, value)| (key.into(), value)));
        self.finish_with(key, fields)
    }

    pub fn finish_with(
        self,
        key: &str,
        mut fields: std::collections::BTreeMap<String, Value>,
    ) -> Result<Value, String> {
        let mut count = self.returned;
        let count_key = if key == "blocks" {
            "matches_returned"
        } else {
            "entries_returned"
        };
        let incomplete = fields.get("complete") == Some(&Value::Bool(false));
        let truncated = fields.get("truncated") == Some(&Value::Bool(true));
        fields.extend([
            (key.into(), Value::Array(self.rows)),
            (count_key.into(), Value::number(count)),
            ("offset".into(), Value::number(self.offset)),
            (
                "next_offset".into(),
                if self.more {
                    Value::number(self.offset.saturating_add(count))
                } else {
                    Value::Null
                },
            ),
            ("truncated".into(), Value::Bool(self.more || truncated)),
            ("complete".into(), Value::Bool(!self.more && !incomplete)),
            (
                "output_limit_bytes".into(),
                Value::number(super::super::OUTPUT_LIMIT),
            ),
        ]);
        let mut result = Value::Object(fields);
        let mut refitted = false;
        while result.encode().len() > super::super::OUTPUT_LIMIT {
            let Value::Object(fields) = &mut result else {
                unreachable!()
            };
            let Some(Value::Array(rows)) = fields.get_mut(key) else {
                unreachable!()
            };
            if rows.len() <= 1 {
                // A lone row shrinks rather than failing the call; anything
                // still over is previewed in context with its history kept.
                match rows.first_mut() {
                    Some(row) if !refitted => {
                        refitted = true;
                        *row = fit(std::mem::replace(row, Value::Null), RESULT_BYTES / 4);
                        continue;
                    }
                    _ => break,
                }
            }
            let removed = rows.pop().unwrap();
            count -= removed
                .get("lines")
                .and_then(Value::as_array)
                .map_or(1, |lines| {
                    lines
                        .iter()
                        .filter(|line| line.get("byte_offset").is_some())
                        .count()
                });
            fields.insert(count_key.into(), Value::number(count));
            fields.insert(
                "next_offset".into(),
                Value::number(self.offset.saturating_add(count)),
            );
            fields.insert("truncated".into(), Value::Bool(true));
            fields.insert("complete".into(), Value::Bool(false));
        }
        Ok(result)
    }
}

/// Shorten context before the matching line. Never drop paths or offsets.
fn fit(mut row: Value, budget: usize) -> Value {
    let mut clipped = false;
    for include_hits in [false, true] {
        let mut limit = 1024;
        while row.encode().len() > budget && limit > 16 {
            limit /= 2;
            clipped = true;
            shorten(&mut row, limit, include_hits);
        }
    }
    if clipped && let Value::Object(fields) = &mut row {
        fields.insert("clipped".into(), Value::Bool(true));
    }
    row
}

fn shorten(value: &mut Value, limit: usize, include_hits: bool) {
    match value {
        Value::String(text) if text.len() > limit => {
            text.truncate(text.floor_char_boundary(limit));
            text.push('…');
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| shorten(item, limit, include_hits)),
        Value::Object(fields) => {
            if !include_hits && fields.contains_key("byte_offset") {
                return;
            }
            let mut text_shortened = false;
            for (key, item) in fields.iter_mut() {
                if key == "path" {
                    continue;
                }
                if key == "text" && matches!(item, Value::String(text) if text.len() > limit) {
                    text_shortened = true;
                }
                shorten(item, limit, include_hits);
            }
            if text_shortened {
                fields.insert("text_truncated".into(), Value::Bool(true));
            }
        }
        _ => {}
    }
}
