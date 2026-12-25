use super::tests::create;
use super::*;
use crate::{
    backend::{ToolCall, openrouter::OpenRouter},
    events::Event,
    test_support::{Directory, HttpFixture, completion, tool_call},
};
use std::fs;

#[test]
fn failed_group_receipt_cancels_children_before_start_gate_opens() {
    let project = Directory::new();
    let home = Directory::new();
    let server = crate::test_support::server::Server::start(|listener, stop| {
        usize::from(crate::test_support::server::accept(&listener, &stop).is_ok())
    });
    let endpoint = format!("{}/chat/completions", server.endpoint);
    let mut parent = Agent::new(
        OpenRouter::fixture(endpoint),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let handle = parent.sessions().unwrap();
    handle
        .delete(&std::collections::BTreeSet::new(), || {})
        .unwrap();

    let error = parent.agent_tool(&create()).unwrap_err();
    assert!(error.contains("session was deleted"));
    assert!(parent.collaboration().snapshot().is_empty());
    assert!(parent.collaboration().events_since(0).1.is_empty());
    assert_eq!(
        server.finish(),
        0,
        "cancelled child must not reach the backend"
    );
}

#[test]
fn waiting_on_an_unreleased_assignment_does_not_authorize_a_write() {
    let project = Directory::new();
    let home = Directory::new();
    let calls = vec![
        tool_call(
            "wait",
            "agent",
            crate::json::parse(r#"{"action":"wait","id":"a1","timeout_ms":0}"#).unwrap(),
        ),
        tool_call(
            "write",
            "write",
            crate::json::parse(r#"{"path":"blocked","content":"no","execution":"after_success"}"#)
                .unwrap(),
        ),
    ];
    let fixture = HttpFixture::new(vec![
        (200, completion("", calls)),
        (200, completion("Done", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    let observer = parent.collaboration();
    observer
        .create(
            project.path(),
            Spec {
                title: "Inspect".into(),
                instructions: "Report".into(),
                context: String::new(),
            },
            |root| parent.new_child(root),
        )
        .unwrap();
    let mut receipts = Vec::new();
    parent
        .run_turn("Wait", &mut |event| {
            if let Event::ToolFinished { result, .. } = event {
                receipts.push(result);
            }
            Ok(())
        })
        .unwrap();
    observer.abort_created(&["a1".into()]);
    let records = receipts[0].get("records").unwrap().as_array().unwrap();
    assert_eq!(records[0].get("state"), Some(&Value::string("running")));
    assert_eq!(receipts[0].get("timed_out"), Some(&Value::Bool(true)));
    assert!(!project.path().join("blocked").exists());
    assert_eq!(
        receipts[1].get("outcome"),
        Some(&Value::string("not_executed"))
    );
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn update_before_worker_handoff_is_received_once_as_initial_assignment() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Version two report", vec![]))]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let observer = parent.collaboration();
    observer
        .create(
            project.path(),
            Spec {
                title: "Inspect".into(),
                instructions: "Version one".into(),
                context: String::new(),
            },
            |root| parent.new_child(root),
        )
        .unwrap();
    observer
        .receipt("created", None, 0, "Agents", vec![])
        .unwrap();
    observer
        .update("a1", Some("Version two".into()), None)
        .unwrap();
    observer.release_created(&["a1".into()]);
    let records = observer
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(
        records[0].get("received_version").and_then(Value::as_usize),
        Some(2)
    );
    let receipts = observer.events_since(0).1;
    assert_eq!(
        receipts
            .iter()
            .filter(|event| event.get("kind").and_then(Value::as_str) == Some("received"))
            .count(),
        1
    );
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].body.encode().contains("Version two"));
    assert!(!requests[0].body.encode().contains("Version one"));
}

pub(super) fn action(name: &str) -> Value {
    Value::object([("action", Value::string(name)), ("id", Value::string("a1"))])
}

#[test]
fn closed_assignment_leaves_history_but_not_active_context_after_resume() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("Completed report", vec![])),
        (200, completion("Next report", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.agent_tool(&create()).unwrap();
    parent
        .collaboration()
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    parent.agent_tool(&action("close")).unwrap();
    assert!(parent.collaboration().snapshot().is_empty());
    assert!(!parent.request_environment().contains("a1 Inspect"));
    let close_event = parent
        .collaboration()
        .events_since(0)
        .1
        .into_iter()
        .find(|event| event.get("kind").and_then(Value::as_str) == Some("closed"))
        .unwrap();
    assert_eq!(close_event.get("version"), Some(&Value::number(1)));
    let closed = &close_event
        .get("records")
        .and_then(Value::as_array)
        .unwrap()[0];
    assert_eq!(closed.get("closed"), Some(&Value::Bool(true)));
    assert_eq!(
        closed
            .get("report")
            .and_then(|report| report.get("text"))
            .and_then(Value::as_str),
        Some("Completed report")
    );
    let id = parent.sessions().unwrap().id();
    parent.save_session().unwrap();
    drop(parent);

    let mut resumed = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert!(resumed.collaboration().snapshot().is_empty());
    assert!(!resumed.request_environment().contains("a1 Inspect"));
    let created = resumed.agent_tool(&create()).unwrap();
    assert_eq!(
        created
            .get("created")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("id"))
            .and_then(Value::as_str),
        Some("a2")
    );
    resumed
        .collaboration()
        .wait(
            Some("a2"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(resumed.collaboration().snapshot().len(), 1);
    resumed
        .agent_tool(&Value::object([
            ("action", Value::string("close")),
            ("id", Value::string("a2")),
        ]))
        .unwrap();
    assert!(resumed.collaboration().snapshot().is_empty());
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn closing_idle_child_stops_its_background_process() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "heartbeat",
                    "bash",
                    Value::object([
                        (
                            "command",
                            Value::string("while :; do printf x >> heartbeat; sleep 0.05; done"),
                        ),
                        ("wait_ms", Value::number(0)),
                    ]),
                )],
            ),
        ),
        (200, completion("Heartbeat started", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    parent.agent_tool(&create()).unwrap();
    parent
        .collaboration()
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    let heartbeat = project.path().join("heartbeat");
    let started = std::time::Instant::now();
    while fs::metadata(&heartbeat).is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "heartbeat did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(parent.processes().active_count(), 0);
    assert_eq!(parent.collaboration().active_process_count(), 1);
    parent.modes().set(crate::mode::Mode::Inspect).unwrap();
    for name in ["close", "stop"] {
        let result = parent.agent_tool(&action(name)).unwrap();
        assert_eq!(result.get("outcome"), Some(&Value::string("unavailable")));
    }
    let combined = parent
        .agent_tool(
            &crate::json::parse(
                r#"{"action":"review","id":"a1","note":"Checked","report_version":1,"close":true}"#,
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(combined.get("outcome"), Some(&Value::string("unavailable")));
    assert_eq!(
        parent.collaboration().snapshot()[0].get("reviewed"),
        Some(&Value::Bool(false))
    );
    let running_size = fs::metadata(&heartbeat).unwrap().len();
    let started = std::time::Instant::now();
    while fs::metadata(&heartbeat).unwrap().len() <= running_size {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "heartbeat did not advance while the collaborator was idle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    parent.agent_tool(&action("close")).unwrap();
    let stopped_size = fs::metadata(&heartbeat).unwrap().len();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(fs::metadata(&heartbeat).unwrap().len(), stopped_size);
    assert!(parent.collaboration().snapshot().is_empty());
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn recovered_return_without_worker_rejects_mutations_without_changing_report() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Completed report", vec![]))]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.agent_tool(&create()).unwrap();
    parent
        .collaboration()
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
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
    let before = resumed.collaboration().snapshot();
    assert_eq!(
        before[0].get("state").and_then(Value::as_str),
        Some("returned")
    );
    let update = Value::object([
        ("action", Value::string("update")),
        ("id", Value::string("a1")),
        ("instructions", Value::string("Try again")),
    ]);
    assert!(resumed.agent_tool(&update).is_err());
    assert!(resumed.agent_tool(&action("stop")).is_err());
    assert_eq!(resumed.collaboration().snapshot(), before);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn malformed_parallel_agent_call_has_no_side_effect() {
    let project = Directory::new();
    let home = Directory::new();
    let mut parent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let call = ToolCall {
        id: "call-1".into(),
        name: "agent".into(),
        arguments: r#"{"action":"create","parallel":"true","tasks":[{"title":"Inspect","instructions":"Report"}]}"#.into(),
    };
    let result = parent.execute_tool(&call);
    assert_eq!(
        result.get("error").and_then(Value::as_str),
        Some("The parallel argument was removed. Use execution instead.")
    );
    assert!(parent.collaboration().snapshot().is_empty());
}

#[test]
fn malformed_optional_parameters_fail_instead_of_using_defaults() {
    let project = Directory::new();
    let home = Directory::new();
    let mut parent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let wait = Value::object([
        ("action", Value::string("wait")),
        ("timeout_ms", Value::string("0")),
    ]);
    assert_eq!(
        parent.agent_tool(&wait).unwrap_err(),
        "timeout_ms must be an integer"
    );
    let create = Value::object([
        ("action", Value::string("create")),
        (
            "tasks",
            Value::Array(vec![Value::object([
                ("title", Value::string("Inspect")),
                ("instructions", Value::string("Report")),
                ("context", Value::number(1)),
            ])]),
        ),
    ]);
    assert_eq!(
        parent.agent_tool(&create).unwrap_err(),
        "context must be a string"
    );
    assert!(parent.collaboration().snapshot().is_empty());
}

#[test]
fn retired_assignment_options_are_rejected_before_starting_any_children() {
    let project = Directory::new();
    let home = Directory::new();
    let mut parent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    for value in [
        Value::string("shared"),
        Value::string("isolated"),
        Value::Null,
    ] {
        let task = Value::object([
            ("title", Value::string("Inspect")),
            ("instructions", Value::string("Report")),
            ("workspace", value),
        ]);
        let valid = create().get("tasks").and_then(Value::as_array).unwrap()[0].clone();
        let request = Value::object([
            ("action", Value::string("create")),
            ("tasks", Value::Array(vec![valid, task])),
        ]);
        let error = parent.agent_tool(&request).unwrap_err();
        assert!(error.contains("workspace"), "{error}");
    }
    let mut group = create();
    if let Value::Object(fields) = &mut group {
        fields.insert("workspace".into(), Value::string("isolated"));
    }
    assert!(parent.agent_tool(&group).unwrap_err().contains("workspace"));
    let error = parent.agent_tool(&action("integrate")).unwrap_err();
    assert!(error.contains("Unknown agent action"), "{error}");
    assert!(parent.collaboration().snapshot().is_empty());
    assert!(parent.collaboration().events_since(0).1.is_empty());
}

#[test]
fn final_collaboration_flush_propagates_sink_error_and_checkpoints_turn() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Main answer", vec![]))]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let observer = parent.collaboration();
    let mut emitted = false;
    let result = parent.run_turn("Proceed", &mut |event| {
        match event {
            Event::Message { .. } if !emitted => {
                observer.receipt("created", None, 0, "Agents", vec![])?;
                emitted = true;
            }
            Event::Collaboration { .. } => return Err("sink failed".into()),
            _ => {}
        }
        Ok(())
    });
    assert_eq!(result.unwrap_err(), "sink failed");
    assert!(parent.archive().events.lock().unwrap().iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("turn_error")
            && event.get("error").and_then(Value::as_str) == Some("sink failed")
    }));
    assert_eq!(fixture.finish().len(), 1);
}
