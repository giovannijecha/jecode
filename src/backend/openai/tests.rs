use super::*;
use crate::test_support::server::{self, Server};
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;

type Fixture = Server<Result<(Vec<String>, String), std::io::Error>>;

fn serve(response_status: u16, response_body: impl Into<String>) -> (Fixture, String) {
    serve_with_headers(response_status, response_body, "")
}

fn serve_with_headers(
    response_status: u16,
    response_body: impl Into<String>,
    extra_headers: &'static str,
) -> (Fixture, String) {
    let response_body = response_body.into();
    let server = Server::start(move |listener, stop| {
        let mut stream = server::accept(&listener, &stop)?;
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut headers = Vec::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().unwrap();
            }
            headers.push(line.trim_end().to_owned());
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        write!(
            stream,
            "HTTP/1.1 {response_status} Test\r\n{extra_headers}Content-Type: application/json\r\nx-request-id: req_fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            response_body.len()
        )?;
        stream.write_all(response_body.as_bytes())?;
        Ok((headers, String::from_utf8(body).unwrap()))
    });
    let endpoint = server.endpoint.clone();
    (server, endpoint)
}

#[test]
fn a_connection_lost_before_the_response_can_be_retried() {
    let server = Server::start(|listener, stop| {
        let stream = server::accept(&listener, &stop).unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        // The whole request arrived; the response is lost with the connection.
        reader.read_exact(&mut [0; 2]).unwrap();
    });
    let api = Api::fixture(Session::fixture("fixture-access-token"), &server.endpoint);
    let failure = api
        .post_stream("/responses", "{}", None, &mut |_| Ok(()))
        .err()
        .unwrap();
    assert_eq!(
        failure.kind,
        crate::backend::FailureKind::Temporary,
        "{}",
        failure.message
    );
    assert!(
        failure.message.contains("native HTTP"),
        "{}",
        failure.message
    );
    server.finish();
}

#[test]
fn an_invalid_native_header_stops_without_retry() {
    let api = Api::fixture(
        Session::fixture("fixture-access-token"),
        "http://127.0.0.1:1",
    );
    let failure = api
        .post_stream(
            "/responses",
            "{}",
            Some("invalid\nsession"),
            &mut |_| Ok(()),
        )
        .err()
        .unwrap();
    assert_eq!(failure.kind, crate::backend::FailureKind::Terminal);
    assert!(failure.message.contains("Native HTTP"));
}

#[test]
fn large_stream_reaches_completion_beyond_the_process_capture_limit() {
    let text = "x".repeat(96 * 1024);
    let delta = Value::object([
        ("type", Value::string("response.output_text.delta")),
        ("output_index", Value::number(0)),
        ("delta", Value::string(&text)),
    ]);
    let terminal = Value::object([
        ("type", Value::string("response.completed")),
        (
            "response",
            Value::object([
                ("status", Value::string("completed")),
                (
                    "output",
                    Value::Array(vec![Value::object([
                        ("type", Value::string("message")),
                        ("role", Value::string("assistant")),
                        (
                            "content",
                            Value::Array(vec![Value::object([
                                ("type", Value::string("output_text")),
                                ("text", Value::string(&text)),
                            ])]),
                        ),
                    ])]),
                ),
            ]),
        ),
    ]);
    let (server, endpoint) = serve(
        200,
        format!(
            "data: {}\n\ndata: {}\n\n",
            delta.encode(),
            terminal.encode()
        ),
    );
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let backend = OpenAi::with_api(api, "model-a".into()).unwrap();
    let mut observed = String::new();
    let completion = Backend::sample(&backend, &[], false, None, None, &mut |update| {
        if let backend::Update::TextDelta(delta) = update {
            observed.push_str(&delta);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(observed.len(), text.len());
    assert!(observed == text);
    assert!(completion.text == text);
    server.finish().unwrap();
}

#[test]
fn explicit_quota_overrides_http_rate_limit_classification() {
    for (field, marker) in [
        ("code", "insufficient_quota"),
        ("type", "insufficient_quota"),
    ] {
        let body = format!(
            r#"{{"error":{{"{field}":"{marker}","message":"No credits for fixture-api-key","param":"model"}}}}"#
        );
        let (server, endpoint) = serve_with_headers(429, body, "Retry-After: 7\r\n");
        let api = Api::fixture_api_key("fixture-api-key", &endpoint);
        let failure = api
            .post_stream("/responses", "{}", None, &mut |_| Ok(()))
            .err()
            .unwrap();
        assert_eq!(failure.kind, backend::FailureKind::Terminal);
        assert_eq!(failure.reason, None);
        assert_eq!(failure.retry_after, Some(Duration::from_secs(7)));
        for expected in ["HTTP 429", "req_fixture", "param: model", "[redacted]"] {
            assert!(failure.message.contains(expected), "{failure:?}");
        }
        let diagnostic = failure.diagnostic.unwrap();
        assert!(diagnostic.contains(marker));
        assert!(!diagnostic.contains("fixture-api-key"));
        server.finish().unwrap();
    }
}

#[test]
fn transient_catalog_failure_reaches_turn_preparation() {
    let (server, endpoint) = serve_with_headers(
        503,
        r#"{"error":{"code":"server_error","message":"Temporarily unavailable"}}"#,
        "Retry-After: 7\r\n",
    );
    let mut backend = OpenAi::with_api(
        Api::fixture_api_key("fixture-api-key", &endpoint),
        "model-a".into(),
    )
    .unwrap();
    let failure = backend.prepare_turn().unwrap_err();
    assert_eq!(failure.kind, backend::FailureKind::Temporary);
    assert_eq!(failure.retry_after, Some(Duration::from_secs(7)));
    assert!(failure.message.contains("req_fixture"));
    assert!(failure.diagnostic.unwrap().contains("server_error"));
    let (headers, _) = server.finish().unwrap();
    assert!(headers[0].starts_with("GET /models "));
}

#[test]
fn retry_after_survives_http_and_stream_failures() {
    for (status, body) in [
        (
            429,
            r#"{"error":{"code":"rate_limit_exceeded","message":"Wait"}}"#,
        ),
        (
            200,
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"Wait\"}}}\n\n",
        ),
    ] {
        let (server, endpoint) = serve_with_headers(status, body, "rEtRy-AfTeR: 90\r\n");
        let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
        let backend = OpenAi::with_api(api, "model-a".into()).unwrap();
        let failure = Backend::sample(&backend, &[], false, None, None, &mut |_| Ok(()))
            .err()
            .unwrap();
        assert_eq!(failure.kind, backend::FailureKind::Temporary);
        assert_eq!(failure.retry_after, Some(Duration::from_secs(90)));
        server.finish().unwrap();
    }
}

#[test]
fn request_only_state_uses_a_midconversation_developer_item() {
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
    let request = wire::request("gpt-6.1-sol", Effort::Medium, &messages, false, None).unwrap();
    let input = request.get("input").and_then(Value::as_array).unwrap();
    assert_eq!(input[0].get("role").and_then(Value::as_str), Some("user"));
    assert_eq!(
        input[0].get("content"),
        Some(&Value::string("Durable question"))
    );
    assert_eq!(
        input[1].get("role").and_then(Value::as_str),
        Some("developer")
    );
    assert_eq!(
        input[1].get("content"),
        Some(&Value::string("Changing state"))
    );
    assert!(request.get("prompt_cache_options").is_none());
    assert!(!request.encode().contains("prompt_cache_breakpoint"));
    assert!(!request.encode().contains("jecode_request_state"));
}

#[test]
fn implicit_cache_keeps_durable_history_exact_across_growing_batches() {
    fn add_batch(durable: &mut Vec<Value>, batch: usize) {
        for index in 0..24 {
            durable.push(Value::object([
                ("role", Value::string("tool")),
                (
                    "tool_call_id",
                    Value::string(format!("call_{batch}_{index}")),
                ),
                ("content", Value::string(format!("Result {batch}:{index}"))),
            ]));
        }
    }
    let mut durable = vec![Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Original task")),
    ])];
    let state = Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Changing request state")),
        ("jecode_request_state", Value::Bool(true)),
    ]);
    add_batch(&mut durable, 0);
    let mut first_messages = durable.clone();
    first_messages.push(state.clone());
    let first = wire::request("gpt-6.1-sol", Effort::Medium, &first_messages, false, None).unwrap();
    let first_input = first.get("input").and_then(Value::as_array).unwrap();
    assert_eq!(
        first_input[24].get("output"),
        Some(&Value::string("Result 0:23"))
    );
    let reasoning = Value::object([
        ("type", Value::string("reasoning")),
        (
            "encrypted_content",
            Value::string("opaque-native-reasoning"),
        ),
    ]);
    durable.push(Value::object([
        ("role", Value::string("assistant")),
        ("openai_items", Value::Array(vec![reasoning.clone()])),
    ]));
    add_batch(&mut durable, 1);
    durable.push(state);
    let second = wire::request("gpt-6.1-sol", Effort::Medium, &durable, false, None).unwrap();
    let input = second.get("input").and_then(Value::as_array).unwrap();
    assert_eq!(&first_input[..25], &input[..25]);
    assert_eq!(input[25], reasoning);
    assert_eq!(
        input.last().unwrap().get("role").and_then(Value::as_str),
        Some("developer")
    );
    assert_eq!(
        input.last().unwrap().get("content"),
        Some(&Value::string("Changing request state"))
    );
    assert!(second.get("prompt_cache_options").is_none());
    assert!(!second.encode().contains("prompt_cache_breakpoint"));
}

#[test]
fn request_effort_overrides_selection_without_changing_it() {
    let response = "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Done\"}]}]}}\n\n";
    let (server, endpoint) = serve(200, response);
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let backend = OpenAi::with_api(api, "gpt-6.1-sol".into()).unwrap();
    let result = backend
        .sample_with_effort(Effort::Medium, &[], false, None, None, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(result.text, "Done");
    assert_eq!(backend.effort(), Effort::Default);
    let (_, body) = server.finish().unwrap();
    let request = crate::json::parse(&body).unwrap();
    assert_eq!(
        request
            .get("reasoning")
            .and_then(|value| value.get("effort"))
            .and_then(Value::as_str),
        Some("medium")
    );
}

#[test]
fn local_transport_lists_models_with_scoped_oauth_token() {
    let (server, endpoint) = serve(
        200,
        r#"{"models":[{"slug":"model-a","display_name":"Model A","visibility":"list"}]}"#,
    );
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let models = api.catalog().unwrap();
    let (headers, body) = server.finish().unwrap();
    assert_eq!(models[0].id, "model-a");
    assert!(body.is_empty());
    assert!(headers[0].starts_with("GET /models "));
    assert!(
        headers
            .iter()
            .any(|line| line == "Authorization: Bearer fixture-access-token")
    );
}

mod api_key;

#[test]
fn maintenance_effort_uses_only_catalog_supported_levels() {
    let api = Api::fixture(
        Session::fixture("fixture-access-token"),
        "http://127.0.0.1:1",
    );
    *api.metadata.lock().unwrap() = Some(metadata::parse(&crate::json::parse(
        r#"{"models":[{"slug":"model-a","visibility":"list","supported_reasoning_levels":[{"effort":"low"}]}]}"#,
    )
    .unwrap()).unwrap());
    let backend = OpenAi::with_api(api, "model-a".into()).unwrap();
    assert_eq!(backend.maintenance_effort(Effort::Low), Effort::Low);
    assert_eq!(backend.maintenance_effort(Effort::Medium), Effort::Default);
}

#[test]
fn first_turn_loads_model_capacity_and_reuses_it_within_the_account_handle() {
    let (server, endpoint) = serve(
        200,
        r#"{"models":[{"slug":"model-a","display_name":"Model A","visibility":"list","context_window":500000,"supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}]}"#,
    );
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    *api.metadata.lock().unwrap() = None;
    let mut backend = OpenAi::with_api(api.clone(), "model-a".into()).unwrap();
    assert!(backend.known_limits().is_none());
    assert_eq!(backend.limits().unwrap().unwrap().context, 500_000);
    assert_eq!(backend.known_limits().unwrap().context, 500_000);
    let mut clone = OpenAi::with_api(api, "model-a".into()).unwrap();
    assert_eq!(clone.limits().unwrap().unwrap().context, 500_000);
    let (headers, _) = server.finish().unwrap();
    assert!(headers[0].starts_with("GET /models "));
}

#[test]
fn local_transport_streams_completed_tool_call_only_after_terminal_event() {
    let response = concat!(
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"namespace\":\"jecode\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"{}\"}],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
    );
    let (server, endpoint) = serve(200, response);
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let mut backend = OpenAi::with_api(api, "model-a".into()).unwrap();
    Backend::set_conversation(&mut backend, Some("session-1".into()));
    let messages = [Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Read README")),
    ])];
    let mut updates = Vec::new();
    let completion = backend
        .sample(&messages, true, None, None, &mut |update| {
            updates.push(update);
            Ok(())
        })
        .unwrap();
    let (headers, body) = server.finish().unwrap();
    assert!(headers[0].starts_with("POST /responses "));
    assert!(
        headers
            .iter()
            .any(|line| line == "Authorization: Bearer fixture-access-token")
    );
    assert!(headers.iter().any(|line| line == "session-id: session-1"));
    let request = crate::json::parse(&body).unwrap();
    assert_eq!(
        request.get("prompt_cache_key").and_then(Value::as_str),
        Some("session-1")
    );
    assert_eq!(request.get("store"), Some(&Value::Bool(false)));
    assert_eq!(request.get("stream"), Some(&Value::Bool(true)));
    assert_eq!(
        request.get("tools").and_then(Value::as_array).unwrap()[0]
            .get("type")
            .and_then(Value::as_str),
        Some("namespace")
    );
    assert_eq!(completion.calls.len(), 1);
    assert_eq!(completion.calls[0].arguments, "{\"path\":\"README.md\"}");
    assert_eq!(completion.usage.unwrap().input_tokens, Some(10));
    assert_eq!(
        completion
            .message
            .get("jecode_origin")
            .and_then(|origin| origin.get("account"))
            .and_then(Value::as_str),
        Some(backend.api.account().as_str())
    );
    assert!(matches!(updates[0], backend::Update::Waiting { .. }));
}

#[test]
fn local_transport_preserves_http_error_code_parameter_and_request_id() {
    let (server, endpoint) = serve(
        429,
        r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","param":"model","message":"limit"}}"#,
    );
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let backend = OpenAi::with_api(api, "model-a".into()).unwrap();
    let messages = [Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Hello")),
    ])];
    let failure = backend
        .sample(&messages, false, None, None, &mut |_| Ok(()))
        .err()
        .unwrap();
    server.finish().unwrap();
    assert_eq!(failure.kind, backend::FailureKind::Terminal);
    for part in [
        "HTTP 429",
        "subscription_sharing_usage_limit_exceeded",
        "param: model",
        "req_fixture",
    ] {
        assert!(
            failure.message.contains(part),
            "missing {part}: {}",
            failure.message
        );
    }
    assert!(failure.diagnostic.as_deref().unwrap().contains("\"error\""));
}

#[test]
fn admission_detail_body_is_retained_in_diagnostic() {
    let (server, endpoint) = serve(403, r#"{"detail":"region unavailable"}"#);
    let api = Api::fixture(Session::fixture("fixture-access-token"), &endpoint);
    let backend = OpenAi::with_api(api, "model-a".into()).unwrap();
    let messages = [Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Hello")),
    ])];
    let failure = backend
        .sample(&messages, false, None, None, &mut |_| Ok(()))
        .err()
        .unwrap();
    server.finish().unwrap();
    assert!(failure.message.contains("HTTP 403"));
    assert_eq!(
        failure.diagnostic.as_deref(),
        Some(r#"{"detail":"region unavailable"}"#)
    );
}
