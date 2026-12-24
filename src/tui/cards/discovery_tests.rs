use super::*;

fn tool<'a>(
    name: &'a str,
    arguments: &'a Value,
    result: &'a Value,
    presentation: &'a Presentation,
) -> Tool<'a> {
    Tool {
        name,
        arguments,
        summary: "complete",
        result: Some(result),
        change: None,
        presentation,
    }
}

fn text(card: &Card) -> String {
    card.rows
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn shallower_first_entries_are_drawn_under_their_directories() {
    let entry = |path: &str, kind: &str, depth: usize| {
        Value::object([
            ("path", Value::string(path)),
            ("type", Value::string(kind)),
            ("depth", Value::number(depth)),
        ])
    };
    let result = Value::object([(
        "entries",
        Value::Array(vec![
            entry("a.txt", "file", 1),
            Value::object([
                ("path", Value::string("src")),
                ("type", Value::string("directory")),
            ]),
            entry("z.txt", "file", 1),
            entry("src/a.rs", "file", 2),
            entry("src-old", "directory", 1),
        ]),
    )]);
    let expanded = Presentation {
        expanded: true,
        ..Presentation::default()
    };
    let open = card(
        tool("list", &Value::object([]), &result, &expanded),
        80,
        true,
    );
    let plain: Vec<_> = open.rows.iter().map(Line::plain).collect();
    // (column of the entry kind, path) for each entry row.
    let entries: Vec<_> = plain
        .iter()
        .filter_map(|line| {
            let column = line.find("file  ").or_else(|| line.find("dir  "))?;
            let (_, path) = line[column..].split_once("  ")?;
            Some((column, path.trim()))
        })
        .collect();
    let order: Vec<_> = entries.iter().map(|(_, path)| *path).collect();
    assert_eq!(
        order,
        ["a.txt", "src", "src/a.rs", "src-old", "z.txt"],
        "{plain:?}"
    );
    assert_eq!(entries[2].0, entries[1].0 + 2, "{plain:?}");
    assert_eq!(entries[1].0, entries[3].0, "{plain:?}");
}

#[test]
fn list_compact_and_expanded_show_entries_without_json() {
    let args = Value::object([
        ("path", Value::string("src")),
        ("description", Value::string("Inspect source tree")),
    ]);
    let result = Value::object([
        ("entries_returned", Value::number(2)),
        ("complete", Value::Bool(false)),
        ("next_offset", Value::number(3)),
        (
            "entries",
            Value::Array(vec![
                Value::object([
                    ("path", Value::string("src/agent.rs")),
                    ("type", Value::string("file")),
                    ("depth", Value::number(0)),
                    ("size", Value::number(812)),
                ]),
                Value::object([
                    ("path", Value::string("src/tui")),
                    ("type", Value::string("directory")),
                    ("depth", Value::number(1)),
                ]),
            ]),
        ),
    ]);
    for columns in [40, 80] {
        let collapsed = card(
            tool("list", &args, &result, &Presentation::default()),
            columns,
            true,
        );
        let compact = text(&collapsed);
        assert!(collapsed.hidden, "{compact}");
        assert!(compact.contains("Inspect source tree"), "{compact}");
        assert!(compact.contains("2 entries"), "{compact}");
        assert!(compact.contains("more from 3"), "{compact}");
        assert!(!compact.contains("\"entries\""), "{compact}");
        assert!(!compact.contains("src/agent.rs"), "{compact}");
        let expanded = Presentation {
            expanded: true,
            ..Presentation::default()
        };
        let open = card(tool("list", &args, &result, &expanded), columns, true);
        let full = text(&open);
        assert!(full.contains("src/agent.rs"), "{full}");
        assert!(full.contains("src/tui"), "{full}");
        assert!(full.contains("More from 3"), "{full}");
        assert!(!full.contains("\"entries\""), "{full}");
        assert!(
            open.rows
                .iter()
                .all(|line| crate::tui::text::cells(&line.plain()) <= columns)
        );
    }
}

#[test]
fn search_no_matches_and_partial_errors_remain_legible() {
    let args = Value::object([("query", Value::string("needle"))]);
    let empty = Value::object([
        ("matches_returned", Value::number(0)),
        ("files_searched", Value::number(6)),
        ("complete", Value::Bool(true)),
    ]);
    let expanded = Presentation {
        expanded: true,
        ..Presentation::default()
    };
    let no_matches = text(&card(tool("search", &args, &empty, &expanded), 40, false));
    assert!(no_matches.contains("No matches"), "{no_matches}");
    let partial = Value::object([
        ("matches_returned", Value::number(2)),
        ("files_searched", Value::number(2)),
        ("complete", Value::Bool(false)),
        ("errors_count", Value::number(4)),
        ("skipped", Value::object([("binary", Value::number(1))])),
        (
            "errors",
            Value::Array(vec![Value::object([
                ("path", Value::string("src/private.rs")),
                ("error", Value::string("Permission denied")),
            ])]),
        ),
        (
            "blocks",
            Value::Array(vec![Value::object([
                ("path", Value::string("src/agent.rs")),
                (
                    "lines",
                    Value::Array(vec![
                        Value::object([
                            ("line", Value::number(26)),
                            ("text", Value::string("// caller")),
                        ]),
                        Value::object([
                            ("line", Value::number(27)),
                            ("text", Value::string("let needle = lookup();")),
                            ("byte_offset", Value::number(0)),
                        ]),
                        Value::object([
                            ("line", Value::number(28)),
                            ("text", Value::string("// shared")),
                        ]),
                        Value::object([
                            ("line", Value::number(29)),
                            ("text", Value::string("use_it(needle);")),
                            ("byte_offset", Value::number(104)),
                        ]),
                        Value::object([
                            ("line", Value::number(30)),
                            ("text", Value::string("// tail")),
                            ("text_truncated", Value::Bool(true)),
                        ]),
                    ]),
                ),
            ])]),
        ),
    ]);
    for columns in [40, 80] {
        let compact = text(&card(
            tool("search", &args, &partial, &Presentation::default()),
            columns,
            false,
        ));
        assert!(compact.contains("2 matches"), "{compact}");
        assert!(!compact.contains("// shared"));
        assert!(compact.contains("4 errors"), "{compact}");
        let card = card(tool("search", &args, &partial, &expanded), columns, false);
        let full = text(&card);
        assert!(full.contains("src/agent.rs:27"), "{full}");
        assert!(full.contains("<26: // caller"), "{full}");
        assert!(full.contains("src/agent.rs:29"), "{full}");
        assert_eq!(full.matches("·28: // shared").count(), 1, "{full}");
        assert!(full.contains(">30: // tail …"), "{full}");
        assert!(!full.contains("byte_offset") && !full.contains("blocks"));
        assert!(full.contains("Skipped: binary 1"), "{full}");
        assert!(full.contains("Error src/private.rs: Permission"), "{full}");
        assert!(full.contains("denied"), "{full}");
        assert!(full.contains("3 more errors not shown"), "{full}");
        assert!(full.contains("Partial result"), "{full}");
        assert!(
            card.rows
                .iter()
                .all(|line| crate::tui::text::cells(&line.plain()) <= columns)
        );
    }
}

#[test]
fn expanded_discovery_counts_an_error_even_when_no_diagnostic_fits() {
    let result = Value::object([
        ("entries", Value::Array(vec![])),
        ("complete", Value::Bool(false)),
        ("errors_count", Value::number(1)),
        ("errors", Value::Array(vec![])),
        ("errors_truncated", Value::Bool(true)),
    ]);
    let expanded = Presentation {
        expanded: true,
        ..Presentation::default()
    };
    let list = tool("list", &Value::Null, &result, &expanded);
    let full = text(&card(list, 40, false));
    assert!(full.contains("1 error not shown"), "{full}");
    assert!(full.contains("Partial result"), "{full}");
}

#[test]
fn expanded_recorded_per_hit_receipts_keep_long_multiline_fields_and_errors() {
    let args = Value::object([("query", Value::string("needle"))]);
    let tail = "distinctive_tail_after_the_old_limit";
    let long = format!("{}\n{tail}", "x".repeat(430));
    let result = Value::object([
        ("matches_returned", Value::number(1)),
        ("files_searched", Value::number(1)),
        ("complete", Value::Bool(true)),
        (
            "matches",
            Value::Array(vec![Value::object([
                ("path", Value::string(format!("src/first\n{tail}.rs"))),
                ("line", Value::number(7)),
                ("text", Value::string(&long)),
                (
                    "before",
                    Value::Array(vec![Value::object([
                        ("line", Value::number(6)),
                        ("text", Value::string(&long)),
                    ])]),
                ),
            ])]),
        ),
        (
            "errors",
            Value::Array(vec![Value::object([
                ("path", Value::string("src/broken\nfile.rs")),
                ("error", Value::string(&long)),
            ])]),
        ),
    ]);
    let shown = Presentation {
        expanded: true,
        ..Presentation::default()
    };
    let search_card = card(tool("search", &args, &result, &shown), 40, false);
    let full = text(&search_card);
    assert!(full.matches(tail).count() >= 4, "{full}");
    assert!(!full.contains('↵') && !full.contains('…'), "{full}");
    assert!(
        search_card
            .rows
            .iter()
            .all(|row| crate::tui::text::cells(&row.plain()) <= 40)
    );

    let list = Value::object([(
        "entries",
        Value::Array(vec![Value::object([
            ("path", Value::string(&long)),
            ("type", Value::string("file")),
        ])]),
    )]);
    let open = card(tool("list", &args, &list, &shown), 40, false);
    assert!(text(&open).contains(tail));
    assert!(!text(&open).contains('↵'));
}
