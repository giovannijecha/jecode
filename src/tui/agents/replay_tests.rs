use super::*;

pub(super) fn replay_app(home: &Directory, directory: &Directory) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    App::new(
        agent,
        SessionConfig {
            store: Store::new(home.path().join("config")),
            settings,
        },
        None,
    )
}
#[test]
fn resumed_agent_edit_history_keeps_its_card_and_review_errors() {
    let home = Directory::new();
    let directory = Directory::new();
    let current = replay_app(&home, &directory);
    let archive = current.agent.as_ref().unwrap().archive();
    let mut messages = archive.messages.lock().unwrap();
    messages.push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Review the recorded edits")),
    ]));
    for (id, action, result) in [
        (
            "diff-1",
            "diff",
            Value::object([
                ("source", Value::string("recorded_tool_changes")),
                ("files", Value::Array(vec![Value::string("src/search.rs")])),
            ]),
        ),
        (
            "review-1",
            "review",
            Value::object([("error", Value::string("Review failed"))]),
        ),
    ] {
        let mut arguments = Value::object([
            ("action", Value::string(action)),
            ("id", Value::string("a1")),
        ]);
        if action == "review" {
            set(&mut arguments, "report_version", Value::number(1));
            set(&mut arguments, "note", Value::string("Checked ordering"));
            set(&mut arguments, "close", Value::Bool(true));
        }
        messages.push(Value::object([
            ("role", Value::string("assistant")),
            ("content", Value::string("")),
            (
                "tool_calls",
                Value::Array(vec![crate::test_support::stored_tool_call(
                    id, "agent", arguments,
                )]),
            ),
        ]));
        messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(id)),
            ("content", Value::string(result.encode())),
        ]));
    }
    messages.push(Value::object([
        ("role", Value::string("assistant")),
        ("content", Value::string("Edit history inspected")),
    ]));
    drop(messages);
    current.agent.as_ref().unwrap().save_session().unwrap();
    let id = current.persistence.as_ref().unwrap().id();
    drop(current);

    let mut resumed = replay_app(&home, &directory);
    resumed.resume_session(&id);
    let cards = resumed
        .state
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Tool {
                arguments, result, ..
            } => Some((
                arguments
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_owned(),
                result.as_ref().unwrap().clone(),
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].0, "diff");
    assert_eq!(
        cards[0].1.get("source").and_then(Value::as_str),
        Some("recorded_tool_changes")
    );
    assert!(resumed.state.items.iter().any(|item| matches!(item,
        Item::Text { kind: crate::tui::state::Kind::Error, text } if text.contains("Review failed")
    )));
}

#[test]
fn resumed_agent_events_join_the_chapter_of_the_call_that_caused_them() {
    let home = Directory::new();
    let directory = Directory::new();
    let current = replay_app(&home, &directory);
    let archive = current.agent.as_ref().unwrap().archive();
    let mut messages = archive.messages.lock().unwrap();
    let mut events = archive.events.lock().unwrap();
    events.push(Value::object([
        ("type", Value::string("turn_start")),
        ("after_message", Value::number(messages.len())),
    ]));
    messages.push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Split the search work")),
    ]));
    let work = ("work", Value::string("Split the work"));
    let calls = [
        (
            "create-1",
            "agent",
            Value::object([
                ("action", Value::string("create")),
                (
                    "tasks",
                    Value::Array(vec![Value::object([
                        ("title", Value::string("Search part 1")),
                        ("instructions", Value::string("Implement search")),
                    ])]),
                ),
                work.clone(),
            ]),
        ),
        (
            "read-1",
            "read",
            Value::object([("path", Value::string("src/search.rs")), work]),
        ),
    ];
    for (id, name, arguments) in calls {
        messages.push(Value::object([
            ("role", Value::string("assistant")),
            ("content", Value::string("")),
            (
                "tool_calls",
                Value::Array(vec![crate::test_support::stored_tool_call(
                    id, name, arguments,
                )]),
            ),
        ]));
        if name == "agent" {
            // A returned record, so resuming adds no unknown outcome.
            let mut created = labelled(receipt(vec![record(1, "returned")]), "Split the work");
            set(&mut created, "after_message", Value::number(messages.len()));
            events.push(created);
        }
        messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(id)),
            ("content", Value::string("{}")),
        ]));
    }
    drop((messages, events));
    current.agent.as_ref().unwrap().save_session().unwrap();
    let id = current.persistence.as_ref().unwrap().id();
    drop(current);

    let mut resumed = replay_app(&home, &directory);
    resumed.resume_session(&id);
    resumed.state.width = 100;
    let rows = text(&resumed.state.rows().concat());
    assert!(
        rows.contains("  WORK   Split the work") && rows.contains("2 calls"),
        "{rows}"
    );
    assert!(rows.contains("1 file read · 1 agent created"), "{rows}");
    assert!(rows.contains("AGENTS 1 task assigned"), "{rows}");
}
