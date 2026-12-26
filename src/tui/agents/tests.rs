use super::*;
use crate::{
    agent::Agent,
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    events::Event,
    session::SessionConfig,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
    tui::{
        keys::Decoded,
        line::Line,
        state::{Item, State},
        view,
    },
};
use std::{
    thread,
    time::{Duration, Instant},
};

#[path = "fixtures.rs"]
mod fixtures;
use fixtures::record;

fn event(sequence: usize, kind: &str, number: usize, records: Vec<Value>) -> Value {
    let id = if number == 0 {
        Value::Null
    } else {
        Value::string(format!("a{number}"))
    };
    let details = if kind == "created" {
        records
            .iter()
            .map(|record| record.get("id").unwrap().clone())
            .collect()
    } else {
        Vec::new()
    };
    Value::object([
        ("type", Value::string("collaboration")),
        ("sequence", Value::number(sequence)),
        ("kind", Value::string(kind)),
        ("id", id),
        ("number", Value::number(number)),
        ("title", Value::string(format!("Search part {number}"))),
        (
            "version",
            Value::number(if kind == "created" { 0 } else { 2 }),
        ),
        ("summary", Value::string("Agent summary")),
        ("details", Value::Array(details)),
        ("records", Value::Array(records)),
    ])
}

fn receipt(records: Vec<Value>) -> Value {
    event(1, "created", 0, records)
}

/// A receipt written by an agent call during a turn.
fn agent_receipt(mut event: Value) -> Value {
    set(&mut event, "in_turn", Value::Bool(true));
    set(&mut event, "in_call", Value::Bool(true));
    set(&mut event, "agent_call", Value::Bool(true));
    event
}

fn set(record: &mut Value, key: &str, value: Value) {
    if let Value::Object(fields) = record {
        fields.insert(key.into(), value);
    }
}

fn text(rows: &[Line]) -> String {
    rows.iter().map(Line::plain).collect::<Vec<_>>().join("\n")
}

fn all(state: &State) -> String {
    text(&state.rows().concat())
}

#[test]
fn model_written_titles_reports_and_names_are_sanitized() {
    let mut agent = record(1, "returned");
    set(&mut agent, "title", Value::string("Title \u{1b}[31mred"));
    set(
        &mut agent,
        "report",
        Value::object([
            ("version", Value::number(1)),
            ("text", Value::string("Report \u{1b}]0;owned\u{7}")),
        ]),
    );
    let mut returned = event(2, "returned", 1, vec![agent.clone()]);
    set(&mut returned, "title", Value::string("Title \u{1b}[31mred"));
    let mut state = State {
        width: 80,
        height: 24,
        collaboration: vec![agent],
        ..State::default()
    };
    state.collaboration_event(returned);
    let rows = all(&state);
    state.agents_panel = Some(Panel {
        expanded: Some("a1".into()),
        ..Default::default()
    });
    let list = text(&view::composer_frame(&state, "fixture/model", "fixture").live);
    assert!(
        list.contains("Title [ESC][31mred") && list.contains("Report [ESC]"),
        "{list}"
    );
    assert!(!rows.contains('\u{1b}') && !list.contains('\u{1b}'));
}

#[test]
fn panel_report_and_nested_escape_keep_the_exact_main_draft() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let mut app = App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        SessionConfig {
            store: Store::new(directory.path().join("config")),
            settings,
        },
        None,
    );
    app.state.editor.insert("unsent main instruction");
    app.state.editor.cursor = 6;
    let draft = app.state.editor.clone();
    app.state.activity = Some(crate::tui::activity::Activity::new());
    app.open_agents();
    app.state.collaboration = vec![
        record(1, "running"),
        record(2, "returned"),
        record(20, "running"),
    ];
    let list = text(&view::composer_frame(&app.state, "fixture/model", "fixture").live);
    assert!(
        list.contains("3 open") && list.contains("returned"),
        "{list}"
    );
    app.input(Decoded::Text("agent 2".into())).unwrap();
    let press = |app: &mut App, code| {
        app.input(Decoded::Key(Key {
            code,
            modifiers: 0,
            character: 0,
        }))
        .unwrap()
    };
    press(&mut app, 13);
    let shown = text(&view::composer_frame(&app.state, "fixture/model", "fixture").live);
    let rows: Vec<_> = shown.lines().collect();
    let at = rows
        .iter()
        .position(|row| row.contains("AGENT 2 "))
        .unwrap();
    assert!(rows[at + 1].contains("Search implemented"), "{shown}");
    assert!(rows[at + 2].contains("AGENT 20"), "{shown}");
    assert!(!shown.contains("Implement search") && !shown.contains("src/search.rs"));
    assert_eq!(
        app.state.collaboration[1].get("reviewed"),
        Some(&Value::Bool(false))
    );
    press(&mut app, 27);
    let panel = app.state.agents_panel.as_ref().unwrap();
    assert!(panel.expanded.is_none());
    assert_eq!(panel.filter.text, "agent 2");
    press(&mut app, 27);
    assert!(app.state.agents_panel.is_none());
    assert_eq!(app.state.editor, draft);
    assert!(fixture.finish().is_empty());
}

#[test]
fn expanded_report_tracks_identity_until_closed() {
    let mut panel = Panel {
        expanded: Some("a1".into()),
        ..Default::default()
    };
    let mut records = vec![record(2, "running"), record(1, "returned")];
    panel.reconcile(&records);
    assert_eq!(panel.selected, 1);
    set(&mut records[1], "closed", Value::Bool(true));
    panel.reconcile(&records);
    assert!(panel.expanded.is_none());
    assert_eq!(panel.filtered(&records), [0]);
}

#[test]
fn reviewed_open_records_remain_inspectable_without_a_pending_footer() {
    let mut reviewed = record(1, "returned");
    set(&mut reviewed, "reviewed", Value::Bool(true));
    set(
        &mut reviewed,
        "checks",
        Value::Array(vec![Value::string("search check failed")]),
    );
    let mut state = State {
        width: 80,
        height: 24,
        collaboration: vec![reviewed],
        ..State::default()
    };
    let normal = view::composer_frame(&state, "fixture/model", "fixture").live;
    assert!(!normal.last().unwrap().plain().contains("AGENTS"));
    state.agents_panel = Some(Panel::default());
    let panel = text(&view::composer_frame(&state, "fixture/model", "fixture").live);
    assert!(
        panel.contains("AGENT 1") && panel.contains("reviewed"),
        "{panel}"
    );
}

#[path = "integration_tests.rs"]
mod integration_tests;

#[path = "replay_tests.rs"]
mod replay_tests;

#[path = "chapter_tests.rs"]
mod chapter_tests;

#[path = "placement_tests.rs"]
mod placement_tests;

#[path = "check_tests.rs"]
mod check_tests;

#[test]
fn only_receipted_agent_actions_replace_tool_cards() {
    for action in ["create", "update", "review", "stop", "close"] {
        assert!(receipt_replaces_tool(&Value::object([(
            "action",
            Value::string(action),
        )])));
    }
    for action in ["list", "inspect", "wait", "diff", "invalid"] {
        assert!(!receipt_replaces_tool(&Value::object([(
            "action",
            Value::string(action),
        )])));
    }
}
