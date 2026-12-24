// List and Search cards painted by the Rust terminal renderer at 40/80 cells:
// cargo test --locked --offline specimen::discovery::discovery_cards -- --ignored --nocapture
use crate::{
    events::tool_summary,
    json::Value,
    tui::{
        cards::{self, Presentation, Tool},
        line::Line,
        text,
        theme::{MUTED, STRONG},
    },
};

fn listing() -> (Value, Value) {
    (
        Value::object([
            ("path", Value::string("src")),
            ("description", Value::string("Inspect implementation files")),
            ("recursive", Value::Bool(true)),
            ("limit", Value::number(3)),
        ]),
        Value::object([
            ("path", Value::string("src")),
            ("entries_returned", Value::number(3)),
            ("offset", Value::number(1)),
            ("next_offset", Value::number(4)),
            ("truncated", Value::Bool(true)),
            ("complete", Value::Bool(false)),
            (
                "entries",
                Value::Array(vec![
                    Value::object([
                        ("path", Value::string("src/agent.rs")),
                        ("type", Value::string("file")),
                        ("size", Value::number(24576)),
                    ]),
                    Value::object([
                        ("path", Value::string("src/tui")),
                        ("type", Value::string("directory")),
                    ]),
                    Value::object([
                        ("path", Value::string("src/tui/cards.rs")),
                        ("type", Value::string("file")),
                        ("depth", Value::number(2)),
                        ("size", Value::number(4096)),
                    ]),
                ]),
            ),
            ("skipped", Value::object([])),
            ("errors_count", Value::number(0)),
        ]),
    )
}

fn search() -> (Value, Value) {
    (
        Value::object([
            ("query", Value::string("tool_summary")),
            ("path", Value::string("src")),
            ("description", Value::string("Find summary usage")),
        ]),
        Value::object([
            ("path", Value::string("src")),
            ("offset", Value::number(1)),
            ("next_offset", Value::Null),
            ("truncated", Value::Bool(false)),
            ("skipped", Value::object([])),
            ("matches_returned", Value::number(2)),
            ("files_searched", Value::number(12)),
            ("complete", Value::Bool(false)),
            ("errors_count", Value::number(2)),
            ("errors_truncated", Value::Bool(true)),
            (
                "blocks",
                Value::Array(vec![Value::object([
                    ("path", Value::string("src/events.rs")),
                    (
                        "lines",
                        Value::Array(vec![
                            Value::object([
                                ("line", Value::number(79)),
                                ("text", Value::string("/// Summarize a tool result.")),
                            ]),
                            Value::object([
                                ("line", Value::number(80)),
                                (
                                    "text",
                                    Value::string(
                                        "pub fn tool_summary(name: &str, result: &Value) -> String {",
                                    ),
                                ),
                                ("byte_offset", Value::number(2013)),
                            ]),
                            Value::object([
                                ("line", Value::number(81)),
                                (
                                    "text",
                                    Value::string(
                                        "    let summary = outcome_summary(name, result);",
                                    ),
                                ),
                            ]),
                            Value::object([
                                ("line", Value::number(82)),
                                ("text", Value::string("    log_tool_summary(&summary);")),
                                ("byte_offset", Value::number(2126)),
                            ]),
                            Value::object([
                                ("line", Value::number(83)),
                                ("text", Value::string("    summary")),
                            ]),
                        ]),
                    ),
                ])]),
            ),
            (
                "errors",
                Value::Array(vec![Value::object([
                    ("path", Value::string("src/private.rs")),
                    ("error", Value::string("Permission denied")),
                ])]),
            ),
        ]),
    )
}

fn card(name: &str, args: &Value, result: &Value, columns: usize, expanded: bool) -> Vec<Line> {
    let presentation = Presentation {
        expanded,
        ..Presentation::default()
    };
    let summary = tool_summary(name, result);
    let card = cards::card(
        Tool {
            name,
            arguments: args,
            summary: &summary,
            result: Some(result),
            change: None,
            presentation: &presentation,
        },
        columns,
        true,
    );
    assert!(
        card.rows
            .iter()
            .all(|row| text::cells(&row.plain()) <= columns)
    );
    card.rows
}

#[test]
#[ignore = "prints List and Search cards for review in a native terminal"]
fn discovery_cards() {
    let mut painted = String::new();
    for columns in [40, 80] {
        for (name, (args, result)) in [("list", listing()), ("search", search())] {
            for expanded in [false, true] {
                let heading = format!(
                    "{name} {} · {columns} columns",
                    if expanded { "expanded" } else { "compact" }
                );
                painted.push_str(&format!("{}\n", Line::new(&heading, STRONG).paint(columns)));
                let rows = card(name, &args, &result, columns, expanded);
                let plain = rows.iter().map(Line::plain).collect::<Vec<_>>().join("\n");
                assert!(!plain.contains("\"matches\""));
                assert!(!plain.contains("\"entries\""));
                if expanded {
                    if name == "list" {
                        assert!(plain.contains("src/agent.rs"));
                        assert!(plain.contains("src/tui/cards.rs"));
                    } else {
                        assert!(plain.contains("src/events.rs:80"));
                        assert!(plain.contains("1 more error not shown"));
                    }
                } else {
                    assert!(plain.contains(if name == "list" {
                        "3 entries"
                    } else {
                        "2 errors"
                    }));
                }
                for row in rows {
                    painted.push_str(&format!("{}\n", row.paint(columns)));
                }
                painted.push_str(&format!("{}\n", Line::new("", MUTED).paint(columns)));
            }
        }
    }
    print!("{painted}");
}
