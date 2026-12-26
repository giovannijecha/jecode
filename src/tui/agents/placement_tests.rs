//! Where agent events land: from what the runtime recorded, never from
//! when the interface happens to see them, and the same after resume.

use super::*;
use crate::test_support::stored_tool_call;

fn started(id: &str, name: &str, arguments: Value) -> Event {
    Event::ToolStarted {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}

fn finished(id: &str, name: &str) -> Event {
    Event::ToolFinished {
        id: id.into(),
        name: name.into(),
        summary: "done".into(),
        result: Value::object([]),
    }
}

fn read(id: &str) -> Value {
    Value::object([("path", Value::string(format!("src/{id}.rs")))])
}

/// The event as the runtime recorded it inside or outside a turn and a
/// call, written by no agent call.
fn recorded(mut event: Value, in_turn: bool, in_call: bool) -> Value {
    set(&mut event, "in_turn", Value::Bool(in_turn));
    set(&mut event, "in_call", Value::Bool(in_call));
    event
}

/// Calls and receipts in order, with Trace groups numbered by first appearance.
fn placement(items: &[Item]) -> Vec<(String, usize)> {
    let mut groups = Vec::new();
    items
        .iter()
        .filter_map(|item| {
            let Item::Tool {
                name, presentation, ..
            } = item
            else {
                return None;
            };
            let group = groups
                .iter()
                .position(|group| *group == presentation.trace_group)
                .unwrap_or_else(|| {
                    groups.push(presentation.trace_group);
                    groups.len() - 1
                });
            Some((name.clone(), group))
        })
        .collect()
}

#[test]
fn a_receipt_polled_before_its_call_starts_still_joins_that_call() {
    let shown = |receipt_first: bool| {
        let home = Directory::new();
        let directory = Directory::new();
        let mut app = super::replay_tests::replay_app(&home, &directory);
        app.state.width = 100;
        app.state.begin_tool_turn();
        for id in ["r1", "r2"] {
            app.worker_event(started(id, "read", read(id)));
            app.worker_event(finished(id, "read"));
        }
        let sent = agent_receipt(event(1, "sent", 1, vec![record(1, "running")]));
        let call = started(
            "u1",
            "agent",
            Value::object([
                ("action", Value::string("update")),
                ("id", Value::string("a1")),
            ]),
        );
        if receipt_first {
            // The observer is polled before the worker's start event arrives.
            assert!(app.show_collaboration(sent));
            app.worker_event(call);
        } else {
            app.worker_event(call);
            app.worker_event(Event::Collaboration { event: sent });
        }
        app.worker_event(finished("u1", "agent"));
        app.worker_event(started("r3", "read", read("r3")));
        app.worker_event(finished("r3", "read"));
        (placement(&app.state.items), all(&app.state))
    };
    let (placed, rows) = shown(true);
    assert_eq!((placed, rows.clone()), shown(false));
    assert!(
        rows.contains("read src/r1.rs") && rows.contains("read src/r3.rs"),
        "{rows}"
    );
    assert_eq!(rows.matches('↳').count(), 1, "{rows}");
}

#[test]
fn process_receipts_keep_their_order_while_a_question_is_open() {
    let home = Directory::new();
    let directory = Directory::new();
    let current = super::replay_tests::replay_app(&home, &directory);
    current.archive.events.lock().unwrap().push(Value::object([
        ("type", Value::string("turn_start")),
        ("after_message", Value::number(1)),
    ]));
    // All three receipts arrive between the saved question and its answer.
    let mut question = crate::json::parse(
        r#"{"questions":[{"id":"format","title":"Format","question":"Which format?"}]}"#,
    )
    .unwrap();
    let call = stored_tool_call("ask", "ask_user", question.clone());
    current.archive.messages.lock().unwrap().extend([
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Export")),
        ]),
        Value::object([
            ("role", Value::string("assistant")),
            ("tool_calls", Value::Array(vec![call])),
        ]),
        Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string("ask")),
            ("content", Value::string(r#"{"outcome":"dismissed"}"#)),
        ]),
    ]);
    set(&mut question, "type", Value::string("user_question"));
    set(&mut question, "tool_call_id", Value::string("ask"));
    let done = |id: &str, after: &str| {
        Value::object([
            ("type", Value::string("process_finished")),
            ("process_id", Value::string(id)),
            ("command", Value::string("build")),
            ("status", Value::string("exited")),
            ("exit_code", Value::number(0)),
            ("after_tool", Value::string(after)),
            ("in_turn", Value::Bool(true)),
        ])
    };
    let returned = recorded(
        event(1, "returned", 1, vec![record(1, "returned")]),
        true,
        true,
    );
    for mut receipt in [
        question,
        done("first", "ask"),
        returned,
        done("second", "collaboration:1"),
    ] {
        set(&mut receipt, "after_message", Value::number(3));
        current.archive.events.lock().unwrap().push(receipt);
    }
    current.agent.as_ref().unwrap().save_session().unwrap();
    let id = current.persistence.as_ref().unwrap().id();
    drop(current);
    let mut resumed = super::replay_tests::replay_app(&home, &directory);
    resumed.resume_session(&id);
    assert_eq!(resumed.persistence.as_ref().unwrap().id(), id);
    let ids: Vec<_> = resumed
        .state
        .items
        .iter()
        .filter_map(|row| match row {
            Item::Tool { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        ["ask", "process:first", "collaboration:1", "process:second"]
    );
}

#[test]
fn resumed_events_take_the_places_they_had_live() {
    let home = Directory::new();
    let directory = Directory::new();
    // A child returns while the first read runs, another after the turn,
    // and a third is still running when the session closes.
    let during = recorded(
        event(1, "returned", 1, vec![record(1, "returned")]),
        true,
        true,
    );
    let late = recorded(
        event(
            2,
            "returned",
            2,
            vec![
                record(1, "returned"),
                record(2, "returned"),
                record(3, "running"),
            ],
        ),
        false,
        false,
    );
    let current = super::replay_tests::replay_app(&home, &directory);
    let archive = current.agent.as_ref().unwrap().archive();
    let mut messages = archive.messages.lock().unwrap();
    let mut events = archive.events.lock().unwrap();
    events.push(Value::object([
        ("type", Value::string("turn_start")),
        ("after_message", Value::number(messages.len())),
    ]));
    let text = |role: &str, text: &str| {
        Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(text)),
        ])
    };
    let calls = |id: &str| {
        Value::object([
            ("role", Value::string("assistant")),
            ("content", Value::string("")),
            (
                "tool_calls",
                Value::Array(vec![stored_tool_call(id, "read", read(id))]),
            ),
        ])
    };
    let result = |id: &str| {
        Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(id)),
            ("content", Value::string("{}")),
        ])
    };
    messages.push(text("user", "Check the source"));
    messages.push(calls("r1"));
    let mut saved = during.clone();
    set(&mut saved, "after_message", Value::number(messages.len()));
    events.push(saved);
    messages.extend([result("r1"), calls("r2"), result("r2")]);
    messages.push(text("assistant", "Both checked."));
    let mut saved = late.clone();
    set(&mut saved, "after_message", Value::number(messages.len()));
    events.push(saved);
    // The automatic review that followed the late return.
    messages.extend([calls("r3"), result("r3")]);
    messages.push(text("assistant", "Reviewed."));
    drop((messages, events));
    current.agent.as_ref().unwrap().save_session().unwrap();
    let id = current.persistence.as_ref().unwrap().id();
    drop(current);

    let mut resumed = super::replay_tests::replay_app(&home, &directory);
    resumed.resume_session(&id);
    resumed.state.width = 100;
    let unknown = resumed
        .state
        .items
        .iter()
        .find_map(|item| match item {
            Item::Tool {
                result: Some(event),
                ..
            } if value(event, "kind") == "unknown" => Some(event.clone()),
            _ => None,
        })
        .expect("resume records the interrupted collaborator");
    assert_eq!(unknown.get("in_turn"), Some(&Value::Bool(false)));

    let mut live = State {
        width: 100,
        ..State::default()
    };
    let user = crate::tui::state::Kind::User;
    let assistant = crate::tui::state::Kind::Assistant;
    live.begin_tool_turn();
    live.message(user, "Check the source");
    live.event(started("r1", "read", read("r1")));
    live.collaboration_event(during);
    live.event(finished("r1", "read"));
    live.event(started("r2", "read", read("r2")));
    live.event(finished("r2", "read"));
    live.message(assistant, "Both checked.");
    live.finish_tool_turn();
    live.collaboration_event(late);
    live.begin_tool_turn();
    live.event(started("r3", "read", read("r3")));
    live.event(finished("r3", "read"));
    live.message(assistant, "Reviewed.");
    live.finish_tool_turn();
    live.collaboration_event(unknown);

    let placed = placement(&resumed.state.items);
    assert_eq!(placed, placement(&live.items));
    for kind in ["returned", "unknown"] {
        assert!(resumed.state.items.iter().any(
            |item| matches!(item, Item::Tool{result:Some(event),..} if value(event,"kind")==kind)
        ));
    }
    let rows = all(&resumed.state);
    assert!(
        rows.contains("read src/r1.rs")
            && rows.contains("collaboration Agent 2 returned")
            && rows.contains("collaboration Agent 3 unknown"),
        "{rows}"
    );
}
