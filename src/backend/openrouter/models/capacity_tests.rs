use super::*;
use crate::backend::Backend;
use crate::effort::Effort;
use crate::test_support::{HttpFixture, completion};

#[test]
fn maintenance_effort_uses_only_advertised_model_capabilities() {
    let catalog = crate::json::parse(
        r#"{"data":[{"id":"fixture/model","context_length":32000,"reasoning":{"supported_efforts":["low","medium"]}}]}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![(200, catalog), (200, completion("ok", vec![]))]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client.limits = None;
    client.prepare_turn().unwrap();
    let resolved = client.maintenance_effort(Effort::Medium);
    assert_eq!(resolved, Effort::Medium);
    assert_eq!(client.maintenance_effort(Effort::High), Effort::Default);
    client
        .sample_with_effort(resolved, &[], false, None, None, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(client.effort(), Effort::Default);
    client.set_model("fixture/other".into()).unwrap();
    assert_eq!(client.maintenance_effort(Effort::Low), Effort::Default);
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].body.get("provider").is_none());
    assert_eq!(
        requests[1]
            .body
            .get("reasoning")
            .and_then(|reasoning| reasoning.get("effort"))
            .and_then(Value::as_str),
        Some("medium")
    );
}

#[test]
fn maintenance_effort_defaults_when_catalog_does_not_advertise_reasoning() {
    let catalog =
        crate::json::parse(r#"{"data":[{"id":"fixture/model","context_length":32000}]}"#).unwrap();
    let fixture = HttpFixture::new(vec![(200, catalog)]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client.limits = None;
    client.limits().unwrap();
    assert_eq!(client.maintenance_effort(Effort::Low), Effort::Default);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn turns_fetch_only_the_model_catalog_once_and_leave_provider_choice_to_openrouter() {
    let catalog = crate::json::parse(
        r#"{"data":[{"id":"fixture/model","context_length":32000,"top_provider":{"max_completion_tokens":4096}}]}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
        (200, catalog),
        (200, completion("First", vec![])),
        (200, completion("Next", vec![])),
        (200, completion("Unlinked", vec![])),
    ]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client.limits = None;
    let backend: &mut dyn Backend = &mut client;
    backend.set_conversation(Some("conversation-1".into()));
    for turn in 0..3 {
        if turn == 2 {
            backend.set_conversation(None);
        }
        backend.prepare().unwrap();
        let limits = backend.prepare_turn().unwrap().unwrap();
        assert_eq!(limits.context, 32000);
        assert_eq!(limits.output, Some(4096));
        assert_eq!(backend.known_limits().unwrap().context, 32000);
        backend
            .sample(&[], true, None, None, &mut |_| Ok(()))
            .unwrap();
    }
    let requests = fixture.finish();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].headers[0].starts_with("GET /models?"));
    for request in &requests[1..] {
        assert!(request.headers[0].starts_with("POST /chat/completions "));
        assert!(request.body.get("provider").is_none());
    }
    for request in &requests[1..3] {
        assert_eq!(
            request.body.get("session_id").and_then(Value::as_str),
            Some("conversation-1")
        );
    }
    assert!(requests[3].body.get("session_id").is_none());
}

#[test]
fn cancelled_turn_stops_before_reading_the_catalog() {
    let mut client = OpenRouter::fixture("http://127.0.0.1:1".into());
    client.limits = None;
    client.api.cancellation.cancel();
    let failure = client.prepare_turn().unwrap_err();
    assert_eq!(failure.message, "Operation cancelled");
}

#[test]
fn output_allowance_respects_both_model_output_and_remaining_context() {
    for (output, input, expected) in [
        (Some(9000), 1000, 9000),
        (Some(9000), 20000, 4000),
        (Some(32000), 1000, 23000),
        (None, 20000, 4000),
        (Some(9000), 25000, 0),
    ] {
        assert_eq!(Limits::new(24000, output).output_allowance(input), expected);
    }
}

#[test]
fn summary_requests_use_plain_text_regardless_of_model_json_support() {
    for supported in [false, true] {
        let parameters = if supported {
            vec![Value::string("response_format")]
        } else {
            vec![]
        };
        let catalog = Value::object([(
            "data",
            Value::Array(vec![
                Value::object([
                    ("id", Value::string("fixture/other")),
                    (
                        "supported_parameters",
                        Value::Array(vec![Value::string("response_format")]),
                    ),
                ]),
                Value::object([
                    ("id", Value::string("fixture/model")),
                    ("context_length", Value::number(24000)),
                    ("supported_parameters", Value::Array(parameters)),
                ]),
            ]),
        )]);
        let fixture = HttpFixture::new(vec![
            (200, catalog),
            (200, completion("Handoff summary", vec![])),
            (200, completion("Done", vec![])),
            (200, completion("Another summary", vec![])),
        ]);
        let mut client = OpenRouter::fixture(fixture.endpoint.clone());
        client.limits = None;
        client.limits().unwrap();
        let messages = [Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Summarize")),
        ])];
        client
            .sample(&messages, false, Some(3000), &mut |_| Ok(()))
            .unwrap();
        client
            .sample(&messages, true, None, &mut |_| Ok(()))
            .unwrap();
        client.set_model("fixture/new-model".into()).unwrap();
        client
            .sample(&messages, false, Some(3000), &mut |_| Ok(()))
            .unwrap();
        let requests = fixture.finish();
        assert_eq!(requests.len(), 4);
        assert!(requests[1].body.get("response_format").is_none());
        assert!(requests[1].body.get("tools").is_none());
        assert!(requests[2].body.get("response_format").is_none());
        assert!(requests[2].body.get("tools").is_some());
        assert!(requests[3].body.get("response_format").is_none());
    }
}
