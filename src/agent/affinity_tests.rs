use super::*;
use crate::test_support::{Directory, HttpFixture, completion};

fn served(text: &str, provider: &str, cost: f64) -> Value {
    let Value::Object(mut fields) = completion(text, vec![]) else {
        unreachable!()
    };
    fields.insert("provider".into(), Value::string(provider));
    fields.insert(
        "usage".into(),
        Value::object([("cost", Value::number(cost))]),
    );
    Value::Object(fields)
}

fn agent(directory: &Directory, endpoint: &str) -> Agent {
    Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(directory.path()).unwrap(),
    )
}

fn assert_native(request: &crate::test_support::Request, id: &str) {
    assert!(
        request.headers[0].starts_with("POST "),
        "{}",
        request.headers[0]
    );
    assert_eq!(
        request.body.get("session_id").and_then(Value::as_str),
        Some(id)
    );
    assert!(request.body.get("provider").is_none());
}

#[test]
fn openrouter_sends_only_completions_and_reports_the_serving_provider_per_turn() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, served("First", "One", 0.002)),
        (200, served("Second", "Three", 0.0031)),
    ]);
    let mut agent = agent(&directory, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    agent.run_turn("First task", &mut |_| Ok(())).unwrap();
    assert_eq!(
        agent.charges().describe().unwrap(),
        "Served by One · $0.002 charged"
    );
    agent.run_turn("Second task", &mut |_| Ok(())).unwrap();
    // Each turn reports only what its own responses said.
    assert_eq!(
        agent.charges().describe().unwrap(),
        "Served by Three · $0.0031 charged"
    );
    let id = agent.sessions().unwrap().id();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_native(request, &id);
    }
}

#[test]
fn a_collaborator_sends_the_main_conversation_id() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, served("Report", "One", 0.001))]);
    let mut agent = agent(&directory, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    agent
        .agent_tool(&Value::object([
            ("action", Value::string("create")),
            (
                "tasks",
                Value::Array(vec![Value::object([
                    ("title", Value::string("Inspect")),
                    ("instructions", Value::string("Return a report")),
                ])]),
            ),
        ]))
        .unwrap();
    agent
        .collaboration()
        .wait(
            Some("a1"),
            std::time::Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    agent.collaboration().stop_all();
    let id = agent.sessions().unwrap().id();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    assert_native(&requests[0], &id);
}

#[test]
fn compaction_and_recovery_keep_cache_affinity_without_an_endpoint_override() {
    let directory = Directory::new();
    // Leave summary room after a rejection of the native prompt and tool contract.
    let prompt = "original objective ".repeat(1500);
    let fixture = HttpFixture::new(vec![
        (
            400,
            Value::object([(
                "error",
                Value::object([
                    ("code", Value::string("context_length_exceeded")),
                    ("message", Value::string("Maximum context length exceeded")),
                ]),
            )]),
        ),
        (200, completion("Original objective retained.", vec![])),
        (200, completion("Original objective retained.", vec![])),
        (200, completion("Original objective retained.", vec![])),
        (200, completion("Original objective retained.", vec![])),
        (200, completion("Finished.", vec![])),
    ]);
    let home = Directory::new();
    let mut agent = agent(&directory, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    let id = agent.sessions().unwrap().id();
    let fixed = agent.current_system_message().encode().len()
        + crate::tools::encoded_size()
        + agent.request_environment().len()
        + prompt.len();
    agent
        .messages
        .lock()
        .unwrap()
        .extend(crate::test_support::prior_compactable_exchange(
            fixed.saturating_mul(3),
        ));
    agent.set_auto_compact(90);
    agent.run_turn(&prompt, &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 6);
    assert!(requests[0].body.get("tools").is_some());
    assert!(
        requests[1].body.get("tools").is_none(),
        "expected a summary"
    );
    for request in &requests {
        assert_native(request, &id);
    }
}

#[test]
fn billed_http_errors_are_reported_once_and_never_replayed() {
    let directory = Directory::new();
    let failure = crate::json::parse(
        r#"{"error":{"message":"Request rejected"},"provider":"BilledHost","usage":{"cost":0.004}}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![(400, failure), (200, completion("OK", vec![]))]);
    let mut agent = agent(&directory, &fixture.endpoint);
    let error = agent.run_turn("First", &mut |_| Ok(())).unwrap_err();
    assert!(error.contains("Request rejected"), "{error}");
    assert_eq!(
        agent.take_charge_summary().as_deref(),
        Some("Served by BilledHost · $0.004 charged")
    );
    agent.run_turn("Second", &mut |_| Ok(())).unwrap();
    assert_eq!(agent.take_charge_summary(), None);
    let requests = fixture.finish();
    assert!(!requests[1].body.encode().contains("BilledHost"));
}

#[test]
fn charges_include_billed_responses_rejected_as_incomplete() {
    let directory = Directory::new();
    let mut truncated = served("Partial output", "One", 0.004);
    let Value::Object(fields) = &mut truncated else {
        unreachable!()
    };
    let Value::Array(choices) = fields.get_mut("choices").unwrap() else {
        unreachable!()
    };
    if let Value::Object(choice) = &mut choices[0] {
        choice.insert("finish_reason".into(), Value::string("length"));
    }
    let fixture = HttpFixture::new(vec![(200, truncated)]);
    let mut agent = agent(&directory, &fixture.endpoint);
    let error = agent.run_turn("A task", &mut |_| Ok(())).unwrap_err();
    assert!(error.contains("finish_reason: length"), "{error}");
    assert_eq!(agent.charges().cost, 0.004);
    assert_eq!(agent.charges().requests, 1);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn last_turn_charges_do_not_follow_conversation_switches() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, served("First", "One", 0.002)),
        (200, served("Second", "Two", 0.003)),
        (200, served("Resumed", "Three", 0.002)),
    ]);
    let mut agent = agent(&directory, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    let first = agent.sessions().unwrap().id();
    agent.run_turn("First task", &mut |_| Ok(())).unwrap();
    assert!(agent.charges().describe().is_some());
    agent
        .start_new("fixture/model".into(), Effort::Default)
        .unwrap();
    let second = agent.sessions().unwrap().id();
    assert_ne!(first, second);
    assert_eq!(agent.charges().describe(), None);
    agent.run_turn("Second task", &mut |_| Ok(())).unwrap();
    assert!(agent.charges().describe().is_some());
    agent.resume(&first).unwrap();
    assert_eq!(agent.charges().describe(), None);
    agent.run_turn("Resumed task", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert_native(&requests[0], &first);
    assert_native(&requests[1], &second);
    assert_native(&requests[2], &first);
}
