use super::completion::parse_completion;
use super::*;
use crate::json;
use crate::test_support::HttpFixture;

#[test]
fn context_capacity_comes_from_the_exact_model_and_is_cached() {
    let fixture = HttpFixture::new(vec![(
        200,
        Value::object([(
            "data",
            Value::Array(vec![
                Value::object([
                    ("id", Value::string("fixture/other")),
                    ("context_length", Value::number(999999)),
                ]),
                Value::object([
                    ("id", Value::string("fixture/model")),
                    ("context_length", Value::number(32768)),
                    (
                        "top_provider",
                        Value::object([("max_completion_tokens", Value::number(4096))]),
                    ),
                ]),
            ]),
        )]),
    )]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client.limits = None;
    let limits = client.limits().unwrap().unwrap();
    assert_eq!(limits.context, 32768);
    assert_eq!(limits.output, Some(4096));
    assert_eq!(client.limits().unwrap().unwrap().context, 32768);
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].headers[0].starts_with("GET /models?"));
}

#[test]
fn native_http_sends_json_and_bearer_auth() {
    let fixture = HttpFixture::new(vec![(200, json::parse(r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"Hello"}}]}"#).unwrap())]);
    let client = OpenRouter::fixture(fixture.endpoint.clone());
    let messages = vec![Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Quote: \"; newline:\n; café 🦀")),
    ])];
    assert_eq!(client.complete(&messages).unwrap().text, "Hello");
    let requests = fixture.finish();
    assert_eq!(
        requests[0].body.get("messages"),
        Some(&Value::Array(messages))
    );
    assert_eq!(
        requests[0]
            .body
            .get("tools")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        crate::tools::definitions().as_array().unwrap().len()
    );
    assert_eq!(
        requests[0]
            .body
            .get("tools")
            .and_then(Value::as_array)
            .unwrap()[0]
            .get("function")
            .and_then(|function| function.get("parameters"))
            .and_then(|parameters| parameters.get("properties"))
            .and_then(|properties| properties.get("work"))
            .and_then(|work| work.get("type"))
            .and_then(Value::as_str),
        Some("string")
    );
    assert!(
        requests[0]
            .headers
            .iter()
            .any(|header| header == "Authorization: Bearer isolated-fixture-key")
    );
    assert!(
        requests[0]
            .headers
            .iter()
            .any(|header| header == "X-OpenRouter-Metadata: enabled")
    );
}

#[test]
fn automatic_cache_control_is_scoped_to_claude_agent_requests() {
    let response = crate::test_support::completion("ok", vec![]);
    let fixture = HttpFixture::new(vec![
        (200, response.clone()),
        (200, response.clone()),
        (200, response),
    ]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client
        .set_model("anthropic/claude-sonnet-4.5".into())
        .unwrap();
    let hello = [hello()];
    client.complete(&hello).unwrap();
    client.sample(&hello, false, None, &mut |_| Ok(())).unwrap();
    client.set_model("openai/gpt-5".into()).unwrap();
    client.complete(&hello).unwrap();
    let requests = fixture.finish();
    assert!(requests[0].body.encode().contains("cache_control"));
    assert!(requests[0].body.get("tools").is_some());
    assert!(!requests[1].body.encode().contains("cache_control"));
    assert!(requests[1].body.get("tools").is_none());
    assert!(
        requests
            .iter()
            .all(|request| request.body.get("cache_control").is_none())
    );
}

fn hello() -> Value {
    Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Hello")),
    ])
}

#[test]
fn automatic_cache_control_accepts_claude_alias_only_for_agent_requests() {
    let response = crate::test_support::completion("ok", vec![]);
    let fixture = HttpFixture::new(vec![
        (200, response.clone()),
        (200, response.clone()),
        (200, response),
    ]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    let alias = "~anthropic/claude-sonnet-latest";
    client.set_model(alias.into()).unwrap();
    let hello = [hello()];
    client.complete(&hello).unwrap();
    client.sample(&hello, false, None, &mut |_| Ok(())).unwrap();
    client.set_model("~openai/gpt-latest".into()).unwrap();
    client.complete(&hello).unwrap();

    let requests = fixture.finish();
    assert_eq!(requests[0].body.get("model"), Some(&Value::string(alias)));
    assert!(requests[0].body.encode().contains("cache_control"));
    assert!(requests[0].body.get("tools").is_some());
    assert!(!requests[1].body.encode().contains("cache_control"));
    assert!(requests[1].body.get("tools").is_none());
    assert!(requests[2].body.get("tools").is_some());
    assert!(
        requests
            .iter()
            .all(|request| request.body.get("cache_control").is_none())
    );
}

#[test]
fn request_effort_is_transient_and_internal_state_marker_is_not_sent() {
    let fixture = HttpFixture::new(vec![(200, crate::test_support::completion("ok", vec![]))]);
    let client = OpenRouter::fixture(fixture.endpoint.clone());
    let message = Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Current request state")),
        ("jecode_request_state", Value::Bool(true)),
    ]);
    let completion = crate::backend::Backend::sample_with_effort(
        &client,
        Effort::Medium,
        &[message],
        false,
        None,
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(completion.text, "ok");
    assert_eq!(client.effort(), Effort::Default);
    let requests = fixture.finish();
    assert_eq!(
        requests[0]
            .body
            .get("reasoning")
            .and_then(|value| value.get("effort"))
            .and_then(Value::as_str),
        Some("medium")
    );
    assert!(!requests[0].body.encode().contains("jecode_request_state"));
}

#[test]
fn claude_cache_covers_anchored_request_state() {
    let fixture = HttpFixture::new(vec![(200, crate::test_support::completion("ok", vec![]))]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client
        .set_model("anthropic/claude-sonnet-4.5".into())
        .unwrap();
    let messages = [
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Durable question")),
        ]),
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Changing state")),
            ("jecode_request_state", Value::Bool(true)),
        ]),
    ];
    crate::backend::Backend::sample(&client, &messages, true, None, None, &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert!(requests[0].body.get("cache_control").is_none());
    let history = requests[0]
        .body
        .get("messages")
        .and_then(Value::as_array)
        .unwrap();
    // State stays where it was first sent, so it belongs to the cached prefix.
    for message in &history[..2] {
        assert!(
            message.get("content").and_then(Value::as_array).unwrap()[0]
                .get("cache_control")
                .is_some()
        );
    }
}

#[test]
fn growing_tool_batches_keep_the_prior_explicit_boundary() {
    fn batch(messages: &mut Vec<Value>, number: usize) {
        messages.push(Value::object([
            ("role", Value::string("assistant")),
            ("content", Value::string("Tool calls")),
        ]));
        for index in 0..24 {
            messages.push(Value::object([
                ("role", Value::string("tool")),
                (
                    "tool_call_id",
                    Value::string(format!("call_{number}_{index}")),
                ),
                ("content", Value::string(format!("Result {number}:{index}"))),
            ]));
        }
    }
    for model in ["anthropic/claude-sonnet-4.5", "openai/gpt-6.1-sol"] {
        let completion = crate::test_support::completion("ok", vec![]);
        let fixture = HttpFixture::new(vec![(200, completion.clone()), (200, completion)]);
        let mut client = OpenRouter::fixture(fixture.endpoint.clone());
        client.set_model(model.into()).unwrap();
        let mut messages = vec![Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Stable task")),
        ])];
        batch(&mut messages, 0);
        // Runtime state is anchored where it was first sent.
        messages.push(Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Anchored request state")),
        ]));
        client
            .sample_owned(
                messages.clone(),
                Effort::Default,
                Some(crate::tools::definitions()),
                None,
                Default::default(),
                &mut |_| Ok(()),
            )
            .unwrap();
        batch(&mut messages, 1);
        client
            .sample_owned(
                messages,
                Effort::Default,
                Some(crate::tools::definitions()),
                None,
                Default::default(),
                &mut |_| Ok(()),
            )
            .unwrap();
        let requests = fixture.finish();
        let first = requests[0]
            .body
            .get("messages")
            .and_then(Value::as_array)
            .unwrap();
        let second = requests[1]
            .body
            .get("messages")
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(
            &first[..27],
            &second[..27],
            "{model} changed the cached prefix"
        );
        for index in [25, 26, 51] {
            assert!(
                second[index]
                    .get("content")
                    .and_then(Value::as_array)
                    .unwrap()[0]
                    .get("cache_control")
                    .is_some()
            );
        }
        assert!(
            requests
                .iter()
                .all(|request| request.body.get("cache_control").is_none())
        );
    }
}

#[test]
fn provider_errors_do_not_expose_credentials() {
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("Rejected isolated-fixture-key"))]),
        )]),
    )]);
    let error = OpenRouter::fixture(fixture.endpoint.clone())
        .complete(&[])
        .err()
        .unwrap();
    assert!(error.contains("HTTP 401"));
    assert!(error.contains("[redacted]"));
    assert!(!error.contains("isolated-fixture-key"));
    fixture.finish();
}

#[test]
fn transport_has_no_fixed_four_megabyte_conversation_limit() {
    let messages = [Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("x".repeat(4 * 1024 * 1024))),
    ])];
    // Encoding and escaping this request can exceed the fixture's usual wait on busy runners.
    let fixture = HttpFixture::with_wait(
        vec![(200, crate::test_support::completion("Accepted.", vec![]))],
        std::time::Duration::from_secs(30),
    );
    let client = OpenRouter::fixture(fixture.endpoint.clone());
    assert_eq!(client.complete(&messages).unwrap().text, "Accepted.");
    assert_eq!(
        fixture.finish()[0].body.get("messages"),
        Some(&Value::Array(messages.to_vec()))
    );
}

#[test]
fn incomplete_and_malformed_tool_calls_are_rejected_before_execution() {
    for response in [
        r#"{"choices":[{"finish_reason":"length","message":{"role":"assistant","content":"partial"}}]}"#,
        r#"{"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","content":null,"tool_calls":[{"id":"x","type":"function","function":{"name":"read","arguments":"{}"}},{"id":"x","type":"function","function":{"name":"write","arguments":"{}"}}]}}]}"#,
        r#"{"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","tool_calls":[]}}]}"#,
    ] {
        assert!(parse_completion(json::parse(response).unwrap()).is_err());
    }
    assert!(OpenRouter::new("bad\nheader".into(), "fixture/model".into()).is_err());
}

#[test]
fn one_hour_retention_reaches_only_claude_breakpoints() {
    let response = crate::test_support::completion("ok", vec![]);
    let fixture = HttpFixture::new(vec![(200, response.clone()), (200, response)]);
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    let messages = [
        Value::object([
            ("role", Value::string("system")),
            ("content", Value::string("Instructions")),
            ("jecode_cache_retention", Value::string("1h")),
        ]),
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Question")),
        ]),
    ];
    for model in ["anthropic/claude-sonnet-4.5", "openai/gpt-6"] {
        client.set_model(model.into()).unwrap();
        crate::backend::Backend::sample(&client, &messages, true, None, None, &mut |_| Ok(()))
            .unwrap();
    }
    let requests = fixture.finish();
    let markers = |index: usize| {
        let body = &requests[index].body;
        assert!(!body.encode().contains("jecode_cache_retention"));
        body.get("messages")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter_map(|message| message.get("content")?.as_array()?[0].get("cache_control"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let long = Value::object([
        ("type", Value::string("ephemeral")),
        ("ttl", Value::string("1h")),
    ]);
    let short = Value::object([("type", Value::string("ephemeral"))]);
    assert_eq!(markers(0), [long.clone(), long]);
    assert_eq!(markers(1), [short.clone(), short]);
}
