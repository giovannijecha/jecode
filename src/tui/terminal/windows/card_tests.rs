use super::{Terminal, probe};
use std::io::{self, Write};

pub(super) fn console() {
    use crate::{events::Event, json::Value, tui::state::State};
    let terminal = Terminal::open().unwrap();
    let (width, height) = terminal.size;
    let mut state = State {
        width,
        height,
        ..State::default()
    };
    state.begin_tool_turn();
    state.event(Event::ToolStarted {
        id: "update".into(),
        name: "write".into(),
        arguments: Value::object([("path", Value::string("src/limit.rs"))]),
    });
    state.event(Event::ToolChanged {
        id: "update".into(),
        change: crate::file_change::Change::between(
            Some("let limit = 10;\n"),
            "let limit = LOGIN_LIMIT;\n",
        )
        .unwrap(),
    });
    state.event(Event::ToolFinished {
        id: "update".into(),
        name: "write".into(),
        summary: "wrote file".into(),
        result: Value::object([("bytes_written", Value::number(25))]),
    });
    state.event(Event::ToolStarted {
        id: "verify".into(),
        name: "bash".into(),
        arguments: Value::object([("command", Value::string("cargo test --locked --offline"))]),
    });
    let result = Value::object([
        ("exit_code", Value::number(0)),
        ("stdout_truncated", Value::Bool(true)),
        ("stdout_bytes", Value::number(2048)),
        ("output_limit_bytes", Value::number(1024)),
    ]);
    state.event(Event::ToolFinished {
        id: "verify".into(),
        name: "bash".into(),
        summary: crate::events::tool_summary("bash", &result),
        result,
    });
    for (id, name, arguments, result) in [
        (
            "fetch",
            "web",
            Value::object([
                ("action", Value::string("fetch")),
                ("url", Value::string("https://example.org/")),
            ]),
            Value::object([
                ("status", Value::number(200)),
                ("bytes", Value::number(12)),
                ("path", Value::string("tmp:web/fetches/page.body")),
            ]),
        ),
        (
            "capture",
            "browser",
            Value::object([
                ("action", Value::string("screenshot")),
                ("tab_id", Value::string("tab-1")),
            ]),
            Value::object([
                ("tab_id", Value::string("tab-1")),
                (
                    "screenshot_path",
                    Value::string("tmp:browser/screenshot.png"),
                ),
            ]),
        ),
    ] {
        state.event(Event::ToolStarted {
            id: id.into(),
            name: name.into(),
            arguments,
        });
        state.event(Event::ToolFinished {
            id: id.into(),
            name: name.into(),
            summary: crate::events::tool_summary(name, &result),
            result,
        });
    }
    let rows: Vec<_> = state.rows().into_iter().flatten().collect();
    assert!(
        rows.iter()
            .any(|row| row.plain().starts_with(" UPDATE  src/limit.rs"))
    );
    assert!(
        rows.iter()
            .any(|row| row.plain().contains("1 − let limit = 10;"))
    );
    assert!(
        rows.iter()
            .any(|row| row.plain().contains("1 + let limit = LOGIN_LIMIT;"))
    );
    assert!(rows.iter().any(|row| {
        let value = row.plain();
        value.starts_with("  WORK   Activity") && value.trim_end().ends_with("3 calls")
    }));
    assert!(rows.iter().any(|row| row.plain().contains("1 screenshot")));
    state.finish_tool_turn();
    assert_eq!(state.toggle_tools(), Some((true, 4)));
    let rows: Vec<_> = state.rows().into_iter().flatten().collect();
    assert!(
        rows.iter()
            .any(|row| row.plain().contains("stdout capture kept")),
        "expanded Bash details lost the capture notice"
    );
    assert!(
        rows.iter()
            .any(|row| row.plain().contains("  HTTP   fetch https://example.org/"))
    );
    assert!(
        rows.iter()
            .any(|row| row.plain().contains(" BROWSE  screenshot"))
    );
    let plain: Vec<_> = rows.iter().map(crate::tui::line::Line::plain).collect();
    assert!(plain.iter().any(|row| row.contains("tab-1")), "{plain:#?}");
    assert!(rows.iter().any(|row| {
        row.plain()
            .contains("\"screenshot_path\": \"tmp:browser/screenshot.png\"")
    }));
    let expected: String = (0..height)
        .map(|index| {
            let text = rows.get(index).map_or_else(String::new, |row| row.plain());
            format!(
                "{text}{}",
                " ".repeat(width.saturating_sub(crate::tui::text::cells(&text)))
            )
        })
        .collect();
    let frame = crate::tui::view::Frame {
        header: vec![],
        history: vec![],
        live: rows,
        cursor: None,
        composer: height - 1,
    };
    let output = crate::tui::render::Renderer::new().paint(&frame, width, height);
    write!(io::stdout(), "{output}").unwrap();
    io::stdout().flush().unwrap();
    let snapshot = probe();
    assert_eq!(snapshot.lines().nth(1).unwrap(), expected);
    super::badge_cards::console(&terminal);
    discovery_console(&terminal);
    concurrent_cards(&terminal);
    node_failures(&terminal);
    super::multi_edit_cards::console(&terminal);
    super::steps_cards::console(&terminal);
    drop(terminal);
}

/// Paint the actionable diagnostic while retaining the complete expanded log.
fn node_failures(terminal: &Terminal) {
    use crate::{
        json::Value,
        tui::cards::{self, Presentation, Tool},
    };

    let (physical_width, height) = terminal.size;
    let arguments = Value::object([
        ("action", Value::string("poll")),
        ("process_id", Value::string("p1")),
    ]);
    let result = cards::failure_tests::node_failure();
    for columns in [40, 80] {
        for expanded in [false, true] {
            let presentation = Presentation {
                expanded,
                ..Presentation::default()
            };
            let rows = cards::card(
                Tool {
                    name: "process",
                    arguments: &arguments,
                    result: Some(&result),
                    summary: "exit 126",
                    change: None,
                    presentation: &presentation,
                },
                columns,
                false,
            )
            .rows;
            let plain: Vec<_> = rows.iter().map(crate::tui::line::Line::plain).collect();
            let all = plain.join("\n");
            assert!(
                all.contains("locator.click:") && all.contains("10000ms"),
                "{all}"
            );
            assert_eq!(all.contains("node:internal"), expanded, "{all}");
            assert!(!all.contains("[ESC]"), "{all}");
            assert!(
                plain
                    .iter()
                    .all(|row| crate::tui::text::cells(row) <= columns)
            );
            let expected: String = (0..height)
                .map(|index| {
                    let line = plain.get(index).map_or("", String::as_str);
                    format!(
                        "{line}{}",
                        " ".repeat(physical_width.saturating_sub(crate::tui::text::cells(line)))
                    )
                })
                .collect();
            let frame = crate::tui::view::Frame {
                header: vec![],
                history: vec![],
                live: rows,
                cursor: None,
                composer: height - 1,
            };
            let output = crate::tui::render::Renderer::new().paint(&frame, columns, height);
            write!(io::stdout(), "{output}").unwrap();
            io::stdout().flush().unwrap();
            assert_eq!(
                probe().lines().nth(1).unwrap(),
                expected,
                "native Node failure at {columns} columns, expanded {expanded}"
            );
        }
    }
}

/// Verify native cells while a later read finishes before its earlier peer.
fn concurrent_cards(terminal: &Terminal) {
    use crate::{events::Event, json::Value, tui::state::State};

    let (physical_width, height) = terminal.size;
    for columns in [40, 80] {
        let mut state = State {
            width: columns,
            height,
            ..State::default()
        };
        state.begin_tool_turn();
        for (id, path) in [("first", "src/first.rs"), ("second", "src/second.rs")] {
            state.event(Event::ToolStarted {
                id: id.into(),
                name: "read".into(),
                arguments: Value::object([
                    ("path", Value::string(path)),
                    ("work", Value::string("Inspect sources")),
                ]),
            });
        }
        for phase in 0..3 {
            if phase > 0 {
                state.event(Event::ToolFinished {
                    id: if phase == 1 { "second" } else { "first" }.into(),
                    name: "read".into(),
                    summary: "1 line".into(),
                    result: Value::object([("lines_returned", Value::number(1))]),
                });
            }
            let rows: Vec<_> = state.rows().into_iter().flatten().collect();
            let plain: Vec<_> = rows.iter().map(crate::tui::line::Line::plain).collect();
            let all = plain.join("\n");
            assert!(
                all.lines()
                    .any(|line| line.starts_with("  WORK   Inspect sources")
                        && line.trim_end().ends_with("2 calls")),
                "{all}"
            );
            if phase == 0 {
                assert!(
                    all.contains("first.rs") && all.contains("second.rs"),
                    "{all}"
                );
                assert!(all.contains("2 running"), "{all}");
            } else if phase == 1 {
                assert!(
                    all.contains("first.rs") && all.contains("second.rs"),
                    "{all}"
                );
                assert!(all.contains("1 running"), "{all}");
            }
            let expected: String = (0..height)
                .map(|index| {
                    let line = plain.get(index).map_or("", String::as_str);
                    format!(
                        "{line}{}",
                        " ".repeat(physical_width.saturating_sub(crate::tui::text::cells(line)))
                    )
                })
                .collect();
            let frame = crate::tui::view::Frame {
                header: vec![],
                history: vec![],
                live: rows,
                cursor: None,
                composer: height - 1,
            };
            let output = crate::tui::render::Renderer::new().paint(&frame, columns, height);
            write!(io::stdout(), "{output}").unwrap();
            io::stdout().flush().unwrap();
            assert_eq!(
                probe().lines().nth(1).unwrap(),
                expected,
                "{columns} columns, phase {phase}"
            );
        }
    }
}

/// Exercise discovery cards through the native console and the full frame renderer.
fn discovery_console(terminal: &Terminal) {
    use crate::{events::Event, json::Value, tui::state::State};

    let (physical_width, height) = terminal.size;
    for columns in [40, 80] {
        for (name, arguments, result) in [
            (
                "list",
                Value::object([
                    ("path", Value::string("src")),
                    ("description", Value::string("Inspect source tree")),
                ]),
                Value::object([
                    ("entries_returned", Value::number(2)),
                    ("complete", Value::Bool(true)),
                    (
                        "entries",
                        Value::Array(vec![
                            Value::object([
                                ("path", Value::string("src/agent.rs")),
                                ("type", Value::string("file")),
                                ("depth", Value::number(0)),
                                ("size", Value::number(100)),
                            ]),
                            Value::object([
                                ("path", Value::string("src/tui")),
                                ("type", Value::string("directory")),
                                ("depth", Value::number(0)),
                            ]),
                        ]),
                    ),
                ]),
            ),
            (
                "search",
                Value::object([
                    ("query", Value::string("needle")),
                    ("path", Value::string("src")),
                    ("description", Value::string("Find callers")),
                ]),
                Value::object([
                    ("matches_returned", Value::number(2)),
                    ("files_searched", Value::number(3)),
                    ("complete", Value::Bool(false)),
                    ("errors_count", Value::number(1)),
                    (
                        "blocks",
                        Value::Array(vec![Value::object([
                            ("path", Value::string("src/agent.rs")),
                            (
                                "lines",
                                Value::Array(vec![
                                    Value::object([
                                        ("line", Value::number(26)),
                                        ("text", Value::string("// search")),
                                    ]),
                                    Value::object([
                                        ("line", Value::number(27)),
                                        ("text", Value::string("let needle = find();")),
                                        ("byte_offset", Value::number(126)),
                                    ]),
                                    Value::object([
                                        ("line", Value::number(28)),
                                        ("text", Value::string("// shared")),
                                    ]),
                                    Value::object([
                                        ("line", Value::number(29)),
                                        ("text", Value::string("use_it(needle);")),
                                        ("byte_offset", Value::number(164)),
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
            ),
        ] {
            for expanded in [false, true] {
                let mut state = State {
                    width: columns,
                    height,
                    ..State::default()
                };
                state.begin_tool_turn();
                state.event(Event::ToolStarted {
                    id: name.into(),
                    name: name.into(),
                    arguments: arguments.clone(),
                });
                state.event(Event::ToolFinished {
                    id: name.into(),
                    name: name.into(),
                    summary: crate::events::tool_summary(name, &result),
                    result: result.clone(),
                });
                if expanded {
                    state.finish_tool_turn();
                    assert_eq!(state.toggle_tools(), Some((true, 1)));
                }
                let rows: Vec<_> = state.rows().into_iter().flatten().collect();
                let plain: Vec<_> = rows.iter().map(crate::tui::line::Line::plain).collect();
                let detail = match name {
                    "list" => "src/agent.rs",
                    _ => "src/agent.rs:27",
                };
                assert_eq!(plain.iter().any(|row| row.contains(detail)), expanded);
                if name == "search" {
                    assert_eq!(
                        plain.iter().filter(|row| row.contains("// shared")).count(),
                        usize::from(expanded)
                    );
                    assert_eq!(
                        plain.iter().any(|row| row.contains("src/agent.rs:29")),
                        expanded
                    );
                }
                assert!(
                    plain
                        .iter()
                        .all(|row| crate::tui::text::cells(row) <= columns)
                );
                let frame = crate::tui::view::Frame {
                    header: vec![],
                    history: vec![],
                    live: rows,
                    cursor: None,
                    composer: height - 1,
                };
                let output = crate::tui::render::Renderer::new().paint(&frame, columns, height);
                write!(io::stdout(), "{output}").unwrap();
                io::stdout().flush().unwrap();
                let expected: String = (0..height)
                    .map(|index| {
                        let text = plain.get(index).map_or("", String::as_str);
                        format!(
                            "{text}{}",
                            " ".repeat(
                                physical_width.saturating_sub(crate::tui::text::cells(text))
                            )
                        )
                    })
                    .collect();
                let snapshot = probe();
                assert_eq!(
                    snapshot.lines().nth(1).unwrap(),
                    expected,
                    "native {name} {} at {columns} columns",
                    if expanded { "expanded" } else { "compact" }
                );
            }
        }
    }
}
