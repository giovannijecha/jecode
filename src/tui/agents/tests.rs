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
        line::Line,
        state::{Item, State},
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

#[path = "integration_tests.rs"]
mod integration_tests;

#[path = "replay_tests.rs"]
mod replay_tests;

#[path = "chapter_tests.rs"]
mod chapter_tests;

#[path = "placement_tests.rs"]
mod placement_tests;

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
