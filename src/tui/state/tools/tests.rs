use super::*;
use crate::{
    events::Event,
    json::Value,
    tui::{
        text,
        theme::{DIM, HAIRLINE},
    },
};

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
}

#[test]
fn live_status_owns_unfinished_calls_and_completed_calls_render_as_centered_tool_use_rule() {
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
    assert_eq!(text::cells(&rows[0].plain()), state.width);
    assert!(
        rows[0].plain().contains("─ tool use ─"),
        "{}",
        rows[0].plain()
    );
    assert!(!rows[0].plain().contains("cargo test"));
    finish(&mut state, "r", "read", Value::object([]));
    assert!(
        state.rows()[0][0].plain().contains("─ tool use · 2 ─"),
        "{}",
        state.rows()[0][0].plain()
    );
    start(&mut state, "w", "write", "path", "new.txt");
    finish(&mut state, "w", "write", Value::object([]));
    for width in [2, 8, 13, 18, 40, 44, 80, 120] {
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
                .all(|s| (s.style == DIM || s.style == HAIRLINE) && s.background.is_none())
        );
        assert!(!label.contains("ignored") && !label.contains("raw output"));
        if width >= 17 {
            assert_eq!(text::cells(&label), width);
            assert!(label.contains("─ tool use · 3 ─"), "{label}");
        }
    }
}

#[test]
fn indices_survive_recovery_and_turn_boundaries_without_exposing_arguments_or_output() {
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
        finish(
            &mut state,
            id,
            "web",
            Value::object([("body", Value::string("private body"))]),
        );
        state.finish_tool_turn();
    }
    state.items.remove(0);
    state.reindex_traces();
    let lines = state.rows().concat();
    assert_eq!(
        lines
            .iter()
            .filter(|row| row.plain().contains("─ tool use ─"))
            .count(),
        2
    );
    assert!(!lines.iter().any(|row| row.plain().contains("private")));
    assert!(
        !lines
            .iter()
            .any(|row| row.plain().contains("fixture.example"))
    );
}
