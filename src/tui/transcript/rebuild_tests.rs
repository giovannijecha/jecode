use super::*;
use crate::{events::Event, json::Value};

fn conversation(answer: &str) -> State {
    let mut state = State::default();
    state.begin_tool_turn();
    state.event(Event::ToolStarted {
        id: "read".into(),
        name: "read".into(),
        arguments: Value::object([("path", Value::string("fixture.rs"))]),
    });
    state.event(Event::ToolFinished {
        id: "read".into(),
        name: "read".into(),
        summary: "complete".into(),
        result: Value::object([("content", Value::string("fixture content"))]),
    });
    state.close_tools();
    state.message(Kind::Assistant, answer);
    state.finish_tool_turn();
    state
}

fn complete(layout: &mut Layout, state: &State) {
    for _ in 0..1000 {
        layout.prepare(state, 80, 64);
        if layout.ready(state) {
            return;
        }
    }
    panic!("fixture layout did not finish");
}

#[test]
fn cold_rebuild_preserves_invisible_leading_items_and_live_appends() {
    let mut state = State {
        width: 80,
        ..State::default()
    };
    state.items.push(Item::Text {
        kind: Kind::Assistant,
        text: "   ".into(),
    });
    for i in 0..180 {
        state.message(Kind::User, &format!("request {i}"));
        state.message(Kind::Assistant, "**Answer**");
    }
    let mut layout = Layout::default();
    layout.prepare(&state, 40, 64);
    assert!(layout.filling_history);
    state.event(Event::Streaming {
        text: "New answer".into(),
    });
    layout.prepare(&state, 80, 64);
    assert!(
        layout
            .pending(&state)
            .iter()
            .any(|row| row.plain() == "● New answer")
    );
    state.finish_stream();
    complete(&mut layout, &state);
    assert!(!layout.filling_history);
    assert_eq!(&layout.blocks[1..], state.rows());
}

#[test]
fn a_trace_arriving_during_a_partial_rebuild_keeps_the_final_layout_exact() {
    let mut state = conversation(&"Paragraph with **emphasis**.\n\n".repeat(700));
    let mut layout = Layout::default();
    layout.prepare(&state, 80, 64);
    assert!(!layout.ready(&state));
    state.begin_tool_turn();
    state.process_receipt(Value::object([
        ("command", Value::string("check")),
        ("exit_code", Value::number(1)),
    ]));
    complete(&mut layout, &state);
    let mut fresh = Layout::default();
    complete(&mut fresh, &state);
    assert_eq!(layout.blocks, fresh.blocks);
    assert!(
        layout
            .pending(&state)
            .iter()
            .any(|row| row.plain().contains("exit 1"))
    );
}
