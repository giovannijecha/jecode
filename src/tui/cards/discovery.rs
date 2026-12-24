//! Structured file discovery receipts. The tool's JSON stays out of the TUI.

use super::{Body, line_rows};
use crate::{
    json::Value,
    tui::{line::Line, text, theme::DIM},
};

pub(super) fn render(name: &str, result: &Value, columns: usize, expanded: bool) -> Body {
    if !expanded {
        return Body::new(Vec::new());
    }
    let mut rows = Vec::new();
    if name == "list" {
        // Recursive pages arrive shallower first. Path order nests each entry
        // under its directory, so the depth indentation draws a tree.
        let mut entries: Vec<_> = array(result, "entries").iter().collect();
        entries.sort_by(|left, right| {
            field(left, "path")
                .split('/')
                .cmp(field(right, "path").split('/'))
        });
        for entry in entries {
            let kind = match field(entry, "type") {
                "directory" => "dir",
                "symlink" => "link",
                "file" => "file",
                _ => "other",
            };
            let depth = entry
                .get("depth")
                .and_then(Value::as_usize)
                .unwrap_or(1)
                .min(6);
            let path = text::clean(field(entry, "path"));
            let size = entry
                .get("size")
                .and_then(Value::as_usize)
                .map_or_else(String::new, |size| format!("  {size} B"));
            let line = format!("{}{}  {path}{size}", "  ".repeat(depth), kind);
            push(&mut rows, &line, columns, DIM);
        }
    } else if let Some(blocks) = result.get("blocks").and_then(Value::as_array) {
        for block in blocks {
            let path = text::clean(field(block, "path"));
            let lines = array(block, "lines");
            let last_hit = lines
                .iter()
                .rposition(|line| line.get("byte_offset").is_some());
            let mut seen_hit = false;
            for (index, line) in lines.iter().enumerate() {
                let prefix = if line.get("byte_offset").is_some() {
                    seen_hit = true;
                    format!("{path}:")
                } else if !seen_hit {
                    "  <".into()
                } else if last_hit.is_some_and(|last| index < last) {
                    "  ·".into()
                } else {
                    "  >".into()
                };
                search_line(&mut rows, line, &prefix, columns);
            }
        }
    } else {
        // Saved conversations can contain per-hit receipts. Render the
        // recorded evidence in place, without rewriting the transcript.
        for hit in array(result, "matches") {
            for line in array(hit, "before") {
                search_line(&mut rows, line, "  <", columns);
            }
            let path = text::clean(field(hit, "path"));
            search_line(&mut rows, hit, &format!("{path}:"), columns);
            for line in array(hit, "after") {
                search_line(&mut rows, line, "  >", columns);
            }
        }
    }
    if rows.is_empty() {
        push(
            &mut rows,
            if name == "list" {
                "No entries"
            } else {
                "No matches"
            },
            columns,
            DIM,
        );
    }
    let skipped = result.get("skipped");
    let skipped: Vec<_> = ["hidden", "ignored", "links", "binary", "non_utf8", "other"]
        .into_iter()
        .filter_map(|key| {
            let count = skipped
                .and_then(|value| value.get(key))
                .and_then(Value::as_usize)?;
            (count > 0).then(|| format!("{key} {count}"))
        })
        .collect();
    if !skipped.is_empty() {
        push(
            &mut rows,
            &format!("Skipped: {}", skipped.join(", ")),
            columns,
            DIM,
        );
    }
    let errors = array(result, "errors");
    for error in errors {
        let path = text::clean(field(error, "path"));
        let detail = text::clean(field(error, "error"));
        push(&mut rows, &format!("Error {path}: {detail}"), columns, DIM);
    }
    let omitted = number(result, "errors_count").saturating_sub(errors.len());
    if omitted > 0 {
        let more = if errors.is_empty() { "" } else { " more" };
        let noun = if omitted == 1 { "error" } else { "errors" };
        push(
            &mut rows,
            &format!("{omitted}{more} {noun} not shown"),
            columns,
            DIM,
        );
    }
    if result.get("complete") == Some(&Value::Bool(false)) {
        let continuation = result
            .get("next_offset")
            .and_then(Value::as_usize)
            .map_or_else(
                || "Partial result".into(),
                |next| format!("More from {next}"),
            );
        push(&mut rows, &continuation, columns, DIM);
    }
    Body::new(rows)
}

fn search_line(rows: &mut Vec<Line>, entry: &Value, prefix: &str, columns: usize) {
    let line = number(entry, "line");
    let source = text::clean(field(entry, "text"));
    let clipped = if entry.get("text_truncated") == Some(&Value::Bool(true)) {
        " …"
    } else {
        ""
    };
    push(
        rows,
        &format!("{prefix}{line}: {source}{clipped}"),
        columns,
        DIM,
    );
}

fn push(rows: &mut Vec<Line>, value: &str, columns: usize, style: crate::tui::theme::Style) {
    let source = rows.len() + 2;
    rows.extend(line_rows(
        &Line::new(value, style),
        columns,
        source,
        "    ",
        "    ",
        DIM,
    ));
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or(&[])
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(value: &Value, key: &str) -> usize {
    value.get(key).and_then(Value::as_usize).unwrap_or(0)
}
