use super::*;
use crate::{
    auth::openai::Session as AuthSession,
    backend::{
        openai::{Api, OpenAi},
        openrouter::OpenRouter,
    },
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
};
use std::{fs, time::Duration};

fn operations() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "create",
            "write",
            Value::object([
                ("path", Value::string("created.txt")),
                ("content", Value::string("created content\n")),
            ]),
        ),
        (
            "update",
            "edit",
            Value::object([
                ("path", Value::string("existing.txt")),
                (
                    "edits",
                    Value::Array(vec![Value::object([
                        ("old_text", Value::string("before")),
                        ("new_text", Value::string("after")),
                    ])]),
                ),
            ]),
        ),
        (
            "read_created",
            "read",
            Value::object([("path", Value::string("created.txt"))]),
        ),
        (
            "read_updated",
            "read",
            Value::object([("path", Value::string("existing.txt"))]),
        ),
        (
            "invalid_parallel",
            "read",
            Value::object([
                ("path", Value::string("existing.txt")),
                ("parallel", Value::string("true")),
            ]),
        ),
    ]
}

fn openai_completed(output: Vec<Value>) -> Response {
    let event = Value::object([
        ("type", Value::string("response.completed")),
        (
            "response",
            Value::object([
                ("status", Value::string("completed")),
                ("output", Value::Array(output)),
            ]),
        ),
    ]);
    Response::Stream(vec![(
        Duration::ZERO,
        format!("data: {}\n\n", event.encode()),
    )])
}

fn openai_call(id: &str, name: &str, arguments: Value) -> Value {
    Value::object([
        ("type", Value::string("function_call")),
        ("namespace", Value::string("jecode")),
        ("call_id", Value::string(id)),
        ("name", Value::string(name)),
        ("arguments", Value::string(arguments.encode())),
    ])
}

fn openai_answer(text: &str) -> Value {
    Value::object([
        ("type", Value::string("message")),
        ("role", Value::string("assistant")),
        ("phase", Value::string("final_answer")),
        (
            "content",
            Value::Array(vec![Value::object([
                ("type", Value::string("output_text")),
                ("text", Value::string(text)),
            ])]),
        ),
    ])
}

fn openai_agent(project: &Directory, endpoint: &str) -> Agent {
    let api = Api::fixture(
        AuthSession::fixture("isolated-access-token"),
        endpoint.trim_end_matches("/chat/completions"),
    );
    let backend = OpenAi::with_api(api, "fixture-model".into()).unwrap();
    Agent::with_backend(Box::new(backend), Tools::new(project.path()).unwrap())
}

fn prepare(agent: &mut Agent, home: &Directory) {
    agent.modes().set_default(crate::mode::Mode::Full);
    agent.enable_sessions(home.path()).unwrap();
}

fn invalid_ids_leave_the_session_writable(
    ids: [&str; 2],
    redactor: crate::redact::Redactor,
    diagnostic: &str,
) {
    let project = Directory::new();
    let home = Directory::new();
    let call = |id, path| {
        openai_call(
            id,
            "write",
            Value::object([
                ("path", Value::string(path)),
                ("content", Value::string("fixture")),
            ]),
        )
    };
    let fixture = HttpFixture::streaming(vec![
        openai_completed(vec![call(ids[0], "first.txt"), call(ids[1], "second.txt")]),
        openai_completed(vec![openai_answer("Recovered")]),
    ]);
    let mut agent = openai_agent(&project, &fixture.endpoint);
    agent.include_credentials(redactor);
    prepare(&mut agent, &home);
    let error = agent.run_turn("First", &mut |_| Ok(())).unwrap_err();
    assert!(!project.path().join("first.txt").exists());
    assert!(!project.path().join("second.txt").exists());
    agent.run_turn("Next", &mut |_| Ok(())).unwrap();
    assert!(error.contains(diagnostic), "{error}");
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn duplicate_provider_tool_ids_do_not_execute_or_poison_the_next_save() {
    invalid_ids_leave_the_session_writable(
        ["duplicate", "duplicate"],
        crate::redact::Redactor::empty(),
        "duplicate tool call IDs",
    );
}

#[test]
fn masked_provider_tool_ids_do_not_poison_the_next_save() {
    const FIRST: &str = "fixture-provider-id-secret-one";
    const SECOND: &str = "fixture-provider-id-secret-two";
    let redactor = crate::redact::Redactor::new(FIRST.into());
    redactor.add_secret(SECOND.into());
    invalid_ids_leave_the_session_writable(
        [FIRST, SECOND],
        redactor,
        "tool call ID containing a known credential",
    );
}

fn tool_results(messages: &[Value]) -> Vec<(&str, Value)> {
    messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|message| {
            (
                message.get("tool_call_id").and_then(Value::as_str).unwrap(),
                json::parse(message.get("content").and_then(Value::as_str).unwrap()).unwrap(),
            )
        })
        .collect()
}

fn assert_completed(agent: &Agent, project: &Directory, events: &[String]) -> String {
    assert_eq!(
        fs::read_to_string(project.path().join("created.txt")).unwrap(),
        "created content\n"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("existing.txt")).unwrap(),
        "after\n"
    );
    assert!(!agent.sessions().unwrap().snapshot().pending.active);
    let events = events.iter().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(
        events,
        [
            "start:create",
            "finish:create",
            "start:update",
            "finish:update",
            "start:read_created",
            "start:read_updated",
            "finish:read_created",
            "finish:read_updated",
            "start:invalid_parallel",
            "finish:invalid_parallel",
        ]
    );
    let saved = agent.sessions().unwrap().snapshot();
    let results = tool_results(&saved.messages);
    assert_eq!(
        results.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [
            "create",
            "update",
            "read_created",
            "read_updated",
            "invalid_parallel"
        ]
    );
    assert_eq!(results[0].1.get("status"), Some(&Value::string("created")));
    assert_eq!(results[1].1.get("status"), Some(&Value::string("edited")));
    assert!(results[2].1.encode().contains("created content"));
    assert!(results[3].1.encode().contains("after"));
    assert!(
        results[4]
            .1
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("removed"))
    );
    let changes = saved
        .events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("tool_change"))
        .collect::<Vec<_>>();
    assert_eq!(changes.len(), 2);
    for (change, id) in changes.iter().zip(["create", "update"]) {
        assert_eq!(change.get("tool_call_id").and_then(Value::as_str), Some(id));
        assert!(
            !change
                .get("change")
                .unwrap()
                .get("hunks")
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        changes[0].get("change").unwrap().get("created"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        changes[1].get("change").unwrap().get("created"),
        Some(&Value::Bool(false))
    );
    assert!(
        changes[0]
            .get("after_message")
            .and_then(Value::as_usize)
            .unwrap()
            < changes[1]
                .get("after_message")
                .and_then(Value::as_usize)
                .unwrap()
    );
    agent.sessions().unwrap().id()
}

fn event_order(agent: &mut Agent) -> Vec<String> {
    let mut events = Vec::new();
    agent
        .run_turn(
            "Make independent changes, then inspect them.",
            &mut |event| {
                match event {
                    Event::ToolStarted { id, .. } => events.push(format!("start:{id}")),
                    Event::ToolFinished { id, .. } => events.push(format!("finish:{id}")),
                    _ => {}
                }
                Ok(())
            },
        )
        .unwrap();
    events
}

#[test]
fn openrouter_parallel_arguments_keep_results_changes_and_resume_order() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("existing.txt"), "before\n").unwrap();
    let calls = operations()
        .into_iter()
        .map(|(id, name, arguments)| tool_call(id, name, arguments))
        .collect();
    let fixture = HttpFixture::new(vec![
        (200, completion("", calls)),
        (200, completion("Changes complete.", vec![])),
        (200, completion("Continued.", vec![])),
    ]);
    let mut first = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    prepare(&mut first, &home);
    let events = event_order(&mut first);
    let id = assert_completed(&first, &project, &events);
    first.sessions().unwrap().flush().unwrap();
    drop(first);

    let mut resumed = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert_eq!(
        tool_results(&resumed.sessions().unwrap().snapshot().messages).len(),
        5
    );
    resumed.run_turn("Continue.", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    let next = requests[1]
        .body
        .get("messages")
        .and_then(Value::as_array)
        .unwrap();
    assert_eq!(
        tool_results(next)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        [
            "create",
            "update",
            "read_created",
            "read_updated",
            "invalid_parallel"
        ]
    );
    assert!(requests[2].body.encode().contains("Changes complete."));
    assert_eq!(
        fs::read_to_string(project.path().join("existing.txt")).unwrap(),
        "after\n"
    );
}

#[test]
fn openai_parallel_arguments_keep_results_changes_and_resume_order() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("existing.txt"), "before\n").unwrap();
    let calls = operations()
        .into_iter()
        .map(|(id, name, arguments)| openai_call(id, name, arguments))
        .collect();
    let fixture = HttpFixture::streaming(vec![
        openai_completed(calls),
        openai_completed(vec![openai_answer("Changes complete.")]),
        openai_completed(vec![openai_answer("Continued.")]),
    ]);
    let mut first = openai_agent(&project, &fixture.endpoint);
    prepare(&mut first, &home);
    let events = event_order(&mut first);
    let id = assert_completed(&first, &project, &events);
    first.sessions().unwrap().flush().unwrap();
    drop(first);

    let mut resumed = openai_agent(&project, &fixture.endpoint);
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert_eq!(
        tool_results(&resumed.sessions().unwrap().snapshot().messages).len(),
        5
    );
    resumed.run_turn("Continue.", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    let next = requests[1]
        .body
        .get("input")
        .and_then(Value::as_array)
        .unwrap();
    let outputs = next
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
        .collect::<Vec<_>>();
    assert_eq!(
        outputs
            .iter()
            .map(|item| item.get("call_id").and_then(Value::as_str).unwrap())
            .collect::<Vec<_>>(),
        [
            "create",
            "update",
            "read_created",
            "read_updated",
            "invalid_parallel"
        ]
    );
    assert!(requests[2].body.encode().contains("Changes complete."));
    assert_eq!(
        fs::read_to_string(project.path().join("existing.txt")).unwrap(),
        "after\n"
    );
}
