use super::*;
use crate::{
    effort::Effort,
    test_support::{Directory, stored_tool_call},
};

fn message(role: &str, content: &str) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("content", Value::string(content)),
    ])
}

fn local(after: usize, text: &str) -> Value {
    Value::object([
        ("type", Value::string("local_command")),
        ("command", Value::string("/fixture")),
        ("result", Value::string(text)),
        ("after_message", Value::number(after)),
    ])
}

#[test]
fn recorded_read_steps_keep_paths_encoded_as_json_text() {
    let args = json::parse(r#"{"steps":[{"tool":"read","arguments":{"paths":"[\"a\",\"b\"]"}}]}"#)
        .unwrap();
    let result = json::parse(
        r#"{"steps":[{"tool":"read","result":{
        "files":[{"path":"a"}],"result_file":"output:s:id:stdout","saved_files":1
    }}]}"#,
    )
    .unwrap();
    let mut records = Vec::new();
    step_records(&mut records, "chain", &args, &result, &HashMap::new());
    let Record::Tool {
        arguments, result, ..
    } = &records[0]
    else {
        panic!("expected a read card")
    };
    assert_eq!(
        result.get("result_file").and_then(Value::as_str),
        Some("output:s:id:stdout")
    );
    assert_eq!(
        arguments.get("paths"),
        Some(&Value::Array(vec![Value::string("a"), Value::string("b")]))
    );
}

#[test]
fn returned_turn_hides_reverted_compaction_but_keeps_unrelated_local_commands() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages = vec![
        message("system", "Fixture"),
        message("user", "Unanswered request"),
    ];
    let compaction = Value::object([
        ("type", Value::string("local_command")),
        ("command", Value::string("Context compaction")),
        ("result", Value::string("Reverted compaction")),
        ("after_message", Value::number(2)),
    ]);
    doc.events = vec![
        compaction,
        local(2, "Keep this command"),
        Value::object([
            ("type", Value::string("turn_returned")),
            ("from_message", Value::number(1)),
            ("after_message", Value::number(2)),
        ]),
    ];
    doc.context
        .restore_returned(&doc.events, doc.messages.len());
    super::super::context::validate(&doc).unwrap();
    let results: Vec<_> = doc
        .records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Local { result, .. } => Some(result),
            _ => None,
        })
        .collect();
    assert_eq!(results, ["Keep this command"]);
    assert!(doc.events.iter().any(|event| event.get("result").and_then(Value::as_str) == Some("Reverted compaction")));
}

#[test]
fn records_keep_event_order_at_each_boundary_and_match_reused_tool_ids() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages.push(message("system", "Fixture"));
    doc.messages.push(message("user", "Request"));
    for name in ["read", "write"] {
        let call = stored_tool_call("reused", name, Value::object([]));
        doc.messages.push(Value::object([
            ("role", Value::string("assistant")),
            ("tool_calls", Value::Array(vec![call])),
        ]));
        doc.messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string("reused")),
            ("content", Value::string("{}")),
        ]));
    }
    // Legacy validation allows events stored out of message-boundary order.
    doc.events = vec![
        local(6, "last"),
        local(1, "first"),
        local(4, "middle"),
        local(4, "same boundary"),
    ];
    super::super::context::validate(&doc).unwrap();
    let records = doc.records();
    for record in &records {
        match record {
            Record::Tool { id, result, .. } => {
                assert_eq!(id, "reused");
                assert!(*result == Value::object([]));
            }
            Record::Local { command, .. } => assert_eq!(command, "/fixture"),
            _ => {}
        }
    }
    let names = records
        .into_iter()
        .map(|record| match record {
            Record::Question { .. } => panic!("Unexpected question in local-command fixture"),
            Record::Collaboration { .. } => {
                panic!("Unexpected collaboration in local-command fixture")
            }
            Record::ProcessUpdate { .. } => panic!("Unexpected monitor update"),
            Record::ProcessFinished { .. } => {
                panic!("Unexpected process completion in local-command fixture")
            }
            Record::ProcessRootExited { .. } => {
                panic!("Unexpected process root exit in local-command fixture")
            }
            Record::TurnStart => "turn start".into(),
            Record::Text { text, .. } => text,
            Record::Tool { name, .. } => name,
            Record::Local { result, .. } => result,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "first",
            "Request",
            "read",
            "middle",
            "same boundary",
            "write",
            "last"
        ]
    );
}

#[test]
fn resumed_agent_calls_keep_the_number_saved_with_their_collaborator() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages = vec![message("system", "Fixture"), message("user", "Review")];
    for (call_id, id) in [("wait", "a3"), ("unknown", "a5")] {
        doc.messages.push(Value::object([
            ("role", Value::string("assistant")),
            (
                "tool_calls",
                Value::Array(vec![stored_tool_call(
                    call_id,
                    "agent",
                    Value::object([("action", Value::string("wait")), ("id", Value::string(id))]),
                )]),
            ),
        ]));
        doc.messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(call_id)),
            ("content", Value::string("{}")),
        ]));
    }
    let receipt = |after, id: &str| {
        Value::object([
            ("type", Value::string("collaboration")),
            ("after_message", Value::number(after)),
            (
                "records",
                Value::Array(vec![Value::object([
                    ("id", Value::string(id)),
                    ("number", Value::number(1)),
                ])]),
            ),
        ])
    };
    doc.events = vec![receipt(2, "a3"), receipt(4, "a4")];
    let calls = doc
        .records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Tool { arguments, .. } => Some(arguments),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(crate::events::target("agent", &calls[0]), "wait AGENT 1");
    assert_eq!(crate::events::target("agent", &calls[1]), "wait a5");
    assert_eq!(calls[0].get("id").and_then(Value::as_str), Some("a3"));
}

#[test]
fn a_resumed_agent_step_keeps_its_number_too() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    let wait = Value::object([
        ("action", Value::string("wait")),
        ("id", Value::string("a3")),
    ]);
    let step = Value::object([("tool", Value::string("agent")), ("arguments", wait)]);
    doc.messages = vec![
        message("system", "Fixture"),
        message("user", "Review"),
        Value::object([
            ("role", Value::string("assistant")),
            (
                "tool_calls",
                Value::Array(vec![stored_tool_call(
                    "chain",
                    "steps",
                    Value::object([("steps", Value::Array(vec![step]))]),
                )]),
            ),
        ]),
        Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string("chain")),
            (
                "content",
                Value::string(r#"{"steps":[{"tool":"agent","result":{}}]}"#),
            ),
        ]),
    ];
    doc.events = vec![Value::object([
        ("type", Value::string("collaboration")),
        ("after_message", Value::number(2)),
        (
            "records",
            Value::Array(vec![Value::object([
                ("id", Value::string("a3")),
                ("number", Value::number(1)),
            ])]),
        ),
    ])];
    let arguments = doc
        .records()
        .into_iter()
        .find_map(|record| match record {
            Record::Tool { arguments, .. } => Some(arguments),
            _ => None,
        })
        .unwrap();
    assert_eq!(crate::events::target("agent", &arguments), "wait AGENT 1");
}

#[test]
fn large_histories_restore_all_messages_and_events_in_conversation_order() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages.push(message("system", "Fixture"));
    for index in 0..10000 {
        doc.events
            .push(local(doc.messages.len(), &format!("event {index}")));
        doc.messages
            .push(message("user", &format!("message {index}")));
    }
    let records = doc.records();
    assert_eq!(records.len(), 20000);
    for (index, pair) in records.as_chunks::<2>().0.iter().enumerate() {
        assert!(
            matches!(&pair[0], Record::Local { result, .. } if result == &format!("event {index}"))
        );
        assert!(
            matches!(&pair[1], Record::Text { text, .. } if text == &format!("message {index}"))
        );
    }
}
