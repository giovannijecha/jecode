use super::*;
use crate::{
    events::Event,
    json::Value,
    tui::{text, theme::DIM},
};
use std::time::Duration;

fn start(state: &mut State, id: &str, name: &str, key: &str, target: &str) {
    state.event(Event::ToolStarted {
        id: id.into(),
        name: name.into(),
        arguments: Value::object([
            (key, Value::string(target)),
            ("work", Value::string("ignored")),
            ("description", Value::string("ignored")),
        ]),
    });
}
fn finish(state: &mut State, id: &str, name: &str, result: Value) {
    state.event(Event::ToolFinished {
        id: id.into(),
        name: name.into(),
        summary: "not a label".into(),
        result,
    });
    for item in &mut state.items {
        if let Item::Tool {
            id: current,
            presentation,
            ..
        } = item
            && current == id
        {
            presentation.elapsed = Some(Duration::from_millis(2100));
        }
    }
}

#[test]
fn live_status_owns_unfinished_calls_and_the_trace_keeps_nonzero_exits_in_neutral_ink() {
    let mut state = State::default();
    start(&mut state, "r", "read", "path", "src/lib.rs");
    start(&mut state, "b", "bash", "command", "cargo test");
    assert!(state.rows().concat().is_empty());
    finish(
        &mut state,
        "b",
        "bash",
        Value::object([
            ("exit_code", Value::number(7)),
            ("stdout", Value::string("raw output".repeat(10000))),
        ]),
    );
    let rows = state.rows().concat();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].plain(), "↳ bash cargo test · exit 7 · 2.1s");
    finish(&mut state, "r", "read", Value::object([]));
    assert!(state.rows()[0][0].plain().starts_with("↳ read src/lib.rs"));
    start(&mut state, "w", "write", "path", "new.txt");
    finish(&mut state, "w", "write", Value::object([]));
    for width in [2, 8, 18, 40, 44, 80, 120] {
        state.width = width;
        let lines = state.rows().concat();
        assert_eq!(lines.len(), 1);
        let label = lines[0].plain();
        assert!(text::cells(&label) <= width);
        assert!(lines[0].background.is_none());
        assert!(
            lines[0]
                .spans
                .iter()
                .all(|s| s.style == DIM && s.background.is_none())
        );
        assert!(!label.contains("ignored") && !label.contains("raw output"));
        if width >= 40 {
            assert!(label.contains("bash cargo test · exit 7 · 2.1s"), "{label}");
        }
    }
}

#[test]
fn trace_preserves_failed_outcomes_without_echoing_diagnostics() {
    for (name, raw, expected) in [
        (
            "process",
            r#"{"process_id":"p","status":"timed_out","root_process":{"exit_code":0}}"#,
            "timed out",
        ),
        (
            "process",
            r#"{"process_id":"p","status":"timed_out","root_process":{"exit_code":7}}"#,
            "timed out · root exit 7",
        ),
        ("web", r#"{"status":503,"body":"private"}"#, "error"),
        ("search", r#"{"errors_count":1,"errors":[]}"#, "error"),
        (
            "process",
            r#"{"process_id":"p","status":"stopped"}"#,
            "stopped",
        ),
        (
            "bash",
            r#"{"cancelled":true,"exit_code":null,"root_process":{"exit_code":0}}"#,
            "cancelled",
        ),
        (
            "exec",
            r#"{"outcome":"unknown","exit_code":0,"error":"private"}"#,
            "outcome unknown",
        ),
        (
            "write",
            r#"{"outcome":"not_executed","error":"private"}"#,
            "not run",
        ),
        (
            "edit",
            r#"{"files":[{"changed":true},{"error":"private"}]}"#,
            "error",
        ),
    ] {
        let mut state = State::default();
        start(&mut state, "first", "read", "path", "before");
        finish(&mut state, "first", "read", Value::object([]));
        start(&mut state, "failure", name, "path", "target");
        finish(
            &mut state,
            "failure",
            name,
            crate::json::parse(raw).unwrap(),
        );
        start(&mut state, "last", "read", "path", "after");
        finish(&mut state, "last", "read", Value::object([]));
        let line = state.rows().concat()[0].plain();
        assert!(
            line.contains(expected) && !line.contains("private"),
            "{raw}: {line}"
        );
    }
}

#[test]
fn nonzero_root_exit_survives_later_calls_and_narrow_widths() {
    let mut state = State::default();
    start(&mut state, "first", "read", "path", "before");
    finish(&mut state, "first", "read", Value::object([]));
    start(&mut state, "root", "bash", "command", "build");
    finish(
        &mut state,
        "root",
        "bash",
        crate::json::parse(
            r#"{"process_id":"p","status":"running","root_process":{"exit_code":123}}"#,
        )
        .unwrap(),
    );
    start(&mut state, "last", "read", "path", "after");
    finish(&mut state, "last", "read", Value::object([]));
    for width in [18, 30, 80] {
        state.width = width;
        let line = state.rows().concat()[0].plain();
        assert!(line.contains("root exit 123"), "{line}");
        assert!(text::cells(&line) <= width);
    }
}

#[test]
fn indices_survive_recovery_and_turn_boundaries_without_exposing_url_credentials() {
    let mut state = State::default();
    state.message(crate::tui::state::Kind::User, "withdrawn");
    for id in ["1", "2"] {
        state.begin_tool_turn();
        start(
            &mut state,
            id,
            "web",
            "url",
            "https://private@fixture.example/doc?key=private",
        );
        finish(&mut state, id, "web", Value::object([]));
        state.finish_tool_turn();
    }
    state.items.remove(0);
    state.reindex_traces();
    let lines = state.rows().concat();
    assert_eq!(
        lines
            .iter()
            .filter(|row| row.plain().contains("↳ web fixture.example"))
            .count(),
        2
    );
    assert!(!lines.iter().any(|row| row.plain().contains("private")));
}
