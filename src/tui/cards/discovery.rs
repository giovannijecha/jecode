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
            let depth = number(entry, "depth").min(6);
            let path = text::clean(field(entry, "path"));
            let size = entry
                .get("size")
                .and_then(Value::as_usize)
                .map_or_else(String::new, |size| format!("  {size} B"));
            let line = format!("{}{}  {path}{size}", "  ".repeat(depth), kind);
            push(&mut rows, &line, columns, DIM);
        }
    } else {
        for matched in array(result, "matches") {
            let path = text::clean(field(matched, "path"));
            let line = number(matched, "line");
            let source = text::clean(field(matched, "text"));
            context(&mut rows, matched, "before", "  <", columns);
            let clipped = if matched.get("text_truncated") == Some(&Value::Bool(true)) {
                " …"
            } else {
                ""
            };
            push(
                &mut rows,
                &format!("{path}:{line}: {source}{clipped}"),
                columns,
                DIM,
            );
            context(&mut rows, matched, "after", "  >", columns);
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
    for error in array(result, "errors") {
        let path = text::clean(field(error, "path"));
        let detail = text::clean(field(error, "error"));
        push(&mut rows, &format!("Error {path}: {detail}"), columns, DIM);
    }
    let shown_errors = array(result, "errors").len();
    let total_errors = result
        .get("errors_count")
        .and_then(Value::as_usize)
        .unwrap_or(shown_errors);
    if total_errors > shown_errors {
        push(
            &mut rows,
            &format!("{} more errors not shown", total_errors - shown_errors),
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

fn context(rows: &mut Vec<Line>, matched: &Value, key: &str, prefix: &str, columns: usize) {
    for entry in array(matched, key) {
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
