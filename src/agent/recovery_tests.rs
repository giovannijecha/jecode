use super::*;
use crate::test_support::{Directory, HttpFixture, Response, completion, tool_call};

#[test]
fn turn_usage_distinguishes_rejections_from_interrupted_generations() {
    let directory = Directory::new();
    let measured = || {
        let Value::Object(mut fields) = completion("Answer", vec![]) else {
            unreachable!()
        };
        let usage = crate::json::parse(
            r#"{
            "prompt_tokens":300, "completion_tokens":20,
            "prompt_tokens_details":{"cached_tokens":60,"cache_write_tokens":90}
        }"#,
        )
        .unwrap();
        fields.insert("usage".into(), usage);
        Response::Json(200, Value::Object(fields))
    };
    let interrupted = |usage: &str| {
        Response::Stream(vec![(
            std::time::Duration::ZERO,
            [
                "data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"},\"finish_reason\":null}]}\n\n",
                usage,
                "data: {\"error\":{\"code\":\"server_error\",\"message\":\"Temporary outage\"}}\n\n",
            ].concat(),
        )])
    };
    let fixture = HttpFixture::streaming(vec![
        Response::Json(
            429,
            crate::json::parse(r#"{"error":{"message":"retry"}}"#).unwrap(),
        ),
        measured(),
        interrupted(concat!(
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":2}}\n\n",
            "data: {\"choices\":[],\"usage\":{\"completion_tokens\":4,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\n",
        )),
        measured(),
        interrupted(""),
        measured(),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    for (prompt, input, output, cached) in [
        ("Rejected", Some(300), Some(20), Some(60)),
        ("Merged", Some(400), Some(24), Some(140)),
        ("Incomplete", None, None, None),
    ] {
        agent.run_turn(prompt, &mut |_| Ok(())).unwrap();
        assert_eq!(
            agent.take_turn_summary().0,
            Some(TurnUsage {
                input,
                output,
                cached
            }),
            "{prompt}"
        );
        assert_eq!(agent.take_turn_summary(), (None, None));
    }
    assert_eq!(fixture.finish().len(), 6);
}

#[test]
fn rejected_key_keeps_cli_setup_hint_and_emits_a_clean_ui_diagnostic() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("Rejected isolated-fixture-key"))]),
        )]),
    )]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut ui_message = None;
    let error = agent
        .run_turn("Check the account", &mut |event| {
            if let Event::BackendFailure { reason, diagnostic } = event {
                assert_eq!(reason, crate::backend::FailureReason::RejectedKey);
                ui_message = Some(diagnostic);
            }
            Ok(())
        })
        .unwrap_err();
    assert!(error.ends_with(" Check your key with jecode setup."));
    assert!(error.contains("[redacted]"));
    assert!(!error.contains("isolated-fixture-key"));
    assert_eq!(
        ui_message.as_deref(),
        Some("OpenRouter HTTP 401: Rejected [redacted].")
    );
    fixture.finish();
}

#[test]
fn rate_limit_reason_reaches_recovery_event_without_message_matching() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            429,
            Value::object([(
                "error",
                Value::object([("message", Value::string("unrelated diagnostic"))]),
            )]),
        ),
        (200, completion("Recovered.", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut saw_rate_limit = false;
    agent
        .run_turn("Continue", &mut |event| {
            if let Event::Recovering { reason, error, .. } = event {
                assert_eq!(reason, Some(crate::backend::FailureReason::RateLimited));
                assert!(!error.contains("rate limit"));
                saw_rate_limit = true;
            }
            Ok(())
        })
        .unwrap();
    assert!(saw_rate_limit);
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn an_empty_completion_is_retried_without_replaying_a_completed_tool() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "once",
                    "bash",
                    Value::object([(
                        "command",
                        Value::string("printf 'once\\n' >> executions.txt"),
                    )]),
                )],
            ),
        ),
        (200, completion("", vec![])),
        (200, completion("Recovered.", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    agent.run_turn("Execute once", &mut |_| Ok(())).unwrap();
    assert_eq!(
        std::fs::read_to_string(directory.path().join("executions.txt")).unwrap(),
        "once\n"
    );
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[1].body.get("messages"),
        requests[2].body.get("messages")
    );
}

#[test]
fn an_empty_summary_response_recovers_before_any_tools_can_execute() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![])),
        (200, completion("Keep the goal and next action.", vec![])),
    ]);
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let messages = [Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Summarize")),
    ])];
    let result = agent
        .complete_retry(
            &messages,
            super::recovery::Purpose::Maintenance,
            Some(3000),
            &mut |_| Ok(()),
        )
        .unwrap();
    assert!(result.calls.is_empty());
    assert_eq!(result.text, "Keep the goal and next action.");
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.body.get("tools").is_none())
    );
    assert!(
        agent
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.get("operation").and_then(Value::as_str)
                == Some("context_compaction"))
    );
}

#[test]
fn repeated_empty_responses_stop_with_the_original_request_preserved() {
    let directory = Directory::new();
    let fixture = HttpFixture::new((0..3).map(|_| (200, completion("", vec![]))).collect());
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let error = agent
        .run_turn("Keep this exact goal", &mut |_| Ok(()))
        .unwrap_err();
    assert!(error.contains("empty"));
    assert!(error.contains("preserved"));
    assert_eq!(agent.messages.lock().unwrap().len(), 2);
    assert_eq!(
        agent.messages.lock().unwrap()[1]
            .get("content")
            .and_then(Value::as_str),
        Some("Keep this exact goal")
    );
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn provider_reported_empty_responses_use_the_same_bounded_recovery() {
    let directory = Directory::new();
    let empty = Value::object([(
        "error",
        Value::object([
            (
                "message",
                Value::string("Provider returned an empty response"),
            ),
            ("code", Value::number(502)),
        ]),
    )]);
    let fixture = HttpFixture::new((0..3).map(|_| (502, empty.clone())).collect());
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let error = agent
        .run_turn("Keep the goal", &mut |_| Ok(()))
        .unwrap_err();
    assert!(error.contains("three empty responses"));
    assert_eq!(agent.messages.lock().unwrap().len(), 2);
    assert_eq!(fixture.finish().len(), 3);
}
