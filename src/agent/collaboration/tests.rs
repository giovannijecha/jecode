use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    events::Event,
    test_support::{Directory, HttpFixture, completion, tool_call},
};

pub(super) fn create() -> Value {
    Value::object([
        ("action", Value::string("create")),
        (
            "tasks",
            Value::Array(vec![Value::object([
                ("title", Value::string("Inspect source")),
                ("instructions", Value::string("Report the source state")),
                ("context", Value::string("The project is a fixture")),
            ])]),
        ),
    ])
}

#[test]
fn existing_collaborator_uses_updated_auto_compact_for_later_requests() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "read-1",
                    "read",
                    Value::object([("path", Value::string("missing.txt"))]),
                )],
            ),
        ),
        (200, completion("First report", vec![])),
        (200, completion("Follow-up report", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let mut child = parent.new_child(project.path()).unwrap();
    let archived = child.sessions().unwrap().snapshot();
    assert_eq!(
        archived.messages[0].get("content"),
        child.current_system_message().get("content")
    );
    assert_eq!(
        child.auto_compact_percent(),
        crate::context::AUTO_COMPACT_DEFAULT
    );

    let mut changed_during_turn = false;
    let mut later_statuses = Vec::new();
    child
        .run_turn("Inspect", &mut |event| {
            match event {
                Event::ToolFinished { .. } => {
                    parent.set_auto_compact(95);
                    changed_during_turn = true;
                }
                Event::Context(status) if changed_during_turn => {
                    later_statuses.push(status.auto_compact);
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
    assert!(changed_during_turn);
    assert!(!later_statuses.is_empty());
    assert!(later_statuses.iter().all(|percent| *percent == 95));
    assert_eq!(child.auto_compact_percent(), 95);

    parent.set_auto_compact(90);
    let mut resumed_statuses = Vec::new();
    child
        .run_turn("Follow up", &mut |event| {
            if let Event::Context(status) = event {
                resumed_statuses.push(status.auto_compact);
            }
            Ok(())
        })
        .unwrap();
    assert!(!resumed_statuses.is_empty());
    assert!(resumed_statuses.iter().all(|percent| *percent == 90));
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn collaborator_returns_and_followup_keeps_versions_and_review_explicit() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("First report", vec![])),
        (200, completion("Corrected report", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let created = parent.agent_tool(&create()).unwrap();
    assert_eq!(
        created.get("created").and_then(Value::as_array).unwrap()[0]
            .get("id")
            .and_then(Value::as_str),
        Some("a1")
    );
    let observer = parent.collaboration();
    let first = observer
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    let listing = parent.sessions().unwrap().store().list().unwrap();
    assert_eq!(
        listing.sessions.len(),
        1,
        "child session must stay outside main session picker"
    );
    assert_eq!(
        first[0].get("state").and_then(Value::as_str),
        Some("returned")
    );
    assert_eq!(
        first[0].get("received_version").and_then(Value::as_usize),
        Some(1)
    );
    assert_eq!(first[0].get("reviewed"), Some(&Value::Bool(false)));
    let context = parent.request_environment();
    assert!(context.contains("Only you, the main agent, review"));
    assert!(context.contains("action=review, id, report_version"));
    assert!(context.contains(
        "a1 Inspect source: returned, received assignment v1, report v1, awaiting main-agent review"
    ));
    parent
        .agent_tool(&Value::object([
            ("action", Value::string("update")),
            ("id", Value::string("a1")),
            (
                "instructions",
                Value::string("Report again after correction"),
            ),
        ]))
        .unwrap();
    let second = observer
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(
        second[0].get("state").and_then(Value::as_str),
        Some("returned")
    );
    assert_eq!(
        second[0].get("received_version").and_then(Value::as_usize),
        Some(2)
    );
    assert_eq!(
        second[0]
            .get("report")
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str),
        Some("Corrected report")
    );
    assert_eq!(second[0].get("reviewed"), Some(&Value::Bool(false)));
    parent
        .agent_tool(&Value::object([
            ("action", Value::string("review")),
            ("id", Value::string("a1")),
            ("report_version", Value::number(2)),
            ("note", Value::string("Checked source")),
        ]))
        .unwrap();
    assert_eq!(
        observer.snapshot()[0].get("reviewed"),
        Some(&Value::Bool(true))
    );
    assert!(
        parent
            .request_environment()
            .contains("report v2, reviewed; close when finished")
    );
    let receipts = observer.events_since(0).1;
    assert_eq!(
        receipts
            .iter()
            .filter_map(|v| v.get("kind").and_then(Value::as_str))
            .collect::<Vec<_>>(),
        vec![
            "created", "received", "returned", "sent", "received", "returned", "reviewed"
        ]
    );
    observer.close("a1").unwrap();
    assert!(observer.snapshot().is_empty());
    assert!(
        !parent
            .request_environment()
            .contains("Active collaborators")
    );
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn resume_recovers_records_and_marks_unfinished_work_unknown() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Seeded", vec![]))]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent
        .run_turn("Start project work", &mut |_| Ok(()))
        .unwrap();
    let record = Value::object([
        ("id", Value::string("a1")),
        ("number", Value::number(1)),
        ("title", Value::string("Unfinished")),
        ("state", Value::string("running")),
        ("closed", Value::Bool(false)),
        ("sent_version", Value::number(2)),
        ("received_version", Value::number(1)),
        ("instructions", Value::string("Old")),
        (
            "log",
            Value::Array(vec![Value::object([
                ("kind", Value::string("assignment")),
                ("version", Value::number(1)),
                ("instructions", Value::string("Old")),
            ])]),
        ),
    ]);
    let event = Value::object([
        ("type", Value::string("collaboration")),
        ("kind", Value::string("received")),
        ("sequence", Value::number(1)),
        ("id", Value::string("a1")),
        ("records", Value::Array(vec![record])),
        (
            "after_message",
            Value::number(parent.archive().messages.lock().unwrap().len()),
        ),
    ]);
    parent
        .sessions()
        .unwrap()
        .append_event(&parent.archive(), event)
        .unwrap();
    let id = parent.sessions().unwrap().id();
    parent.save_session().unwrap();
    drop(parent);
    let mut resumed = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    let record = &resumed.collaboration().snapshot()[0];
    assert_eq!(record.get("state").and_then(Value::as_str), Some("unknown"));
    assert_eq!(
        record.get("received_version").and_then(Value::as_usize),
        Some(1)
    );
    assert_eq!(
        resumed
            .collaboration()
            .events_since(0)
            .1
            .last()
            .unwrap()
            .get("kind")
            .and_then(Value::as_str),
        Some("unknown")
    );
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn child_cannot_execute_agent_tool_even_if_backend_returns_one() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call(
                        "delegate",
                        "agent",
                        Value::object([("action", Value::string("list"))]),
                    ),
                    tool_call(
                        "inspect",
                        "read",
                        Value::object([("path", Value::string("source.txt"))]),
                    ),
                ],
            ),
        ),
        (200, completion("Handled the tool results", vec![])),
    ]);
    std::fs::write(project.path().join("source.txt"), "owned source").unwrap();
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.agent_tool(&create()).unwrap();
    let observer = parent.collaboration();
    let result = observer
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(
        result[0].get("state").and_then(Value::as_str),
        Some("returned")
    );
    observer.stop_all();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        let messages = request.body.get("messages").unwrap().as_array().unwrap();
        let system = messages[0].get("content").unwrap().as_str().unwrap();
        assert!(system.contains("Reported files:"));
        assert!(!system.contains("A thoughtful collaborator"));
        assert!(messages[1].encode().contains("Assignment v1:"));
        assert!(!messages[1].encode().contains("Reported files:"));
    }
    let second = requests[1].body.encode();
    assert!(second.contains("Collaborators cannot delegate"));
    assert!(second.contains("owned source"));
}

#[test]
fn group_creation_starts_concurrent_children_and_preserves_one_group_receipt() {
    let project = Directory::new();
    let home = Directory::new();
    let command = |marker| {
        tool_call(
            "check",
            "execute",
            crate::test_support::execute_args(&[marker, "wait:release"]),
        )
    };
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![command("write:first:ready")])),
        (200, completion("", vec![command("write:second:ready")])),
        (200, completion("One", vec![])),
        (200, completion("Two", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    let mut args = create();
    let task = args.get("tasks").and_then(Value::as_array).unwrap()[0].clone();
    if let Value::Object(fields) = &mut args {
        fields.insert("tasks".into(), Value::Array(vec![task.clone(), task]));
    }
    parent.agent_tool(&args).unwrap();
    let observer = parent.collaboration();
    let started = std::time::Instant::now();
    loop {
        if project.path().join("first").exists() && project.path().join("second").exists() {
            let records = observer.snapshot();
            assert_eq!(records.len(), 2);
            for record in records {
                assert_eq!(record.get("state").and_then(Value::as_str), Some("running"));
                let tools = record.get("tools").and_then(Value::as_array).unwrap();
                assert_eq!(
                    tools[0].get("name").and_then(Value::as_str),
                    Some("execute")
                );
            }
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "children did not overlap"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::write(project.path().join("release"), "").unwrap();
    let receipts = observer.events_since(0).1;
    assert_eq!(
        receipts[0].get("kind").and_then(Value::as_str),
        Some("created")
    );
    assert_eq!(receipts[0].get("id"), Some(&Value::Null));
    assert_eq!(
        receipts
            .iter()
            .filter(|event| event.get("kind").and_then(Value::as_str) == Some("created"))
            .count(),
        1
    );
    let finished = observer
        .wait(
            None,
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(finished.len(), 2);
    for child in finished {
        assert_eq!(child.get("state").and_then(Value::as_str), Some("returned"));
    }
    observer.stop_all();
    assert_eq!(fixture.finish().len(), 4);
}
