use super::*;
use crate::test_support::HttpFixture;

fn provider_error(message: &str, code: &str, param: &str) -> Value {
    Value::object([(
        "error",
        Value::object([
            ("message", Value::string("Provider returned error")),
            ("code", Value::number(400)),
            (
                "metadata",
                Value::object([
                    ("provider_name", Value::string("OpenAI")),
                    ("provider_error_code", Value::string(code)),
                    (
                        "raw",
                        Value::string(
                            Value::object([(
                                "error",
                                Value::object([
                                    ("message", Value::string(message)),
                                    ("code", Value::string(code)),
                                    ("param", Value::string(param)),
                                ]),
                            )])
                            .encode(),
                        ),
                    ),
                ]),
            ),
        ]),
    )])
}

#[test]
fn provider_regression_error_identifies_invalid_tool_parameters() {
    let failure = Failure::api(
        &provider_error(
            "A numeric value in the function parameters is too large.",
            "invalid_function_parameters",
            "tools[0].parameters",
        ),
        400,
    );
    assert_eq!(failure.kind, Kind::Terminal);
    for expected in [
        "OpenAI",
        "numeric value",
        "invalid_function_parameters",
        "tools[0].parameters",
    ] {
        assert!(
            failure.message.contains(expected),
            "missing {expected}: {}",
            failure.message
        );
    }
}

#[test]
fn provider_regression_nested_context_error_uses_context_recovery() {
    let failure = Failure::api(
        &provider_error(
            "The maximum context length was exceeded.",
            "context_length_exceeded",
            "messages",
        ),
        400,
    );
    assert_eq!(failure.kind, Kind::Context);
}

#[test]
fn image_error_keeps_provider_detail_and_suggests_a_compatible_model() {
    let detail = "No endpoints found for this model. Filter by Image Support removed sail-research/fp4/us, sail-research/fp4.";
    let value = Value::object([("error", Value::object([("message", Value::string(detail))]))]);
    let failure = Failure::api(&value, 404);

    assert_eq!(failure.kind, Kind::Terminal);
    assert_eq!(
        failure.message,
        format!(
            "OpenRouter HTTP 404: {detail} Use /model to choose an image-capable model or remove the image attachment."
        )
    );
}

#[test]
fn oversized_request_keeps_provider_limit_and_suggests_reducing_input() {
    let detail = "Request body exceeds 8 MiB limit.";
    let value = Value::object([("error", Value::object([("message", Value::string(detail))]))]);
    let failure = Failure::api(&value, 413);

    assert_eq!(failure.kind, Kind::Terminal);
    assert!(failure.message.contains(detail));
    assert!(failure.message.contains("attachments"));
    assert!(failure.message.contains("conversation"));
    assert!(!failure.message.contains(".."));
}

#[test]
fn empty_provider_detail_uses_a_readable_fallback() {
    for detail in ["", "   "] {
        let failure = Failure::api(
            &Value::object([("error", Value::object([("message", Value::string(detail))]))]),
            404,
        );
        assert_eq!(failure.message, "OpenRouter HTTP 404: Request failed.");
    }
}

#[test]
fn api_status_classifies_rate_limits_and_rejected_keys_without_reading_diagnostics() {
    let value = Value::object([(
        "error",
        Value::object([("message", Value::string("unrelated diagnostic"))]),
    )]);
    let limited = Failure::api(&value, 429);
    assert_eq!(limited.kind, Kind::Temporary);
    assert_eq!(limited.reason, Some(FailureReason::RateLimited));
    assert!(!limited.message.contains("rate limit"));

    let rejected = Failure::api(&value, 401);
    assert_eq!(rejected.reason, Some(FailureReason::RejectedKey));
    assert!(
        rejected
            .message
            .ends_with(" Check your key with jecode setup.")
    );
    assert_eq!(
        rejected.diagnostic.as_deref(),
        Some("OpenRouter HTTP 401: unrelated diagnostic.")
    );
}

#[test]
fn forwarded_quota_overrides_generic_provider_code() {
    let value = crate::json::parse(
        r#"{"error":{"metadata":{"provider_error_code":"provider_error",
           "raw":{"error":{"type":"insufficient_quota"}}}}}"#,
    )
    .unwrap();
    let failure = Failure::api(&value, 429);
    assert_eq!(failure.kind, Kind::Terminal);
    assert_eq!(failure.reason, None);
}

#[test]
fn forwarded_insufficient_quota_is_terminal_even_under_a_429() {
    let mut value = provider_error("No credits remain", "insufficient_quota", "model");
    let Value::Object(root) = &mut value else {
        unreachable!()
    };
    let Some(Value::Object(error)) = root.get_mut("error") else {
        unreachable!()
    };
    error.insert("code".into(), Value::number(429));
    let failure = Failure::api(&value, 429);
    assert_eq!(failure.kind, Kind::Terminal);
    assert_eq!(failure.reason, None);
    assert!(failure.message.contains("insufficient_quota"));
}

#[test]
fn provider_regression_nested_error_keeps_diagnostics_and_redacts_credentials() {
    let fixture = HttpFixture::new(vec![(
        400,
        provider_error(
            "Rejected isolated-fixture-key in the supplied parameters.",
            "invalid_function_parameters",
            "tools[0].parameters",
        ),
    )]);
    let error = crate::backend::openrouter::OpenRouter::fixture(fixture.endpoint.clone())
        .complete(&[])
        .err()
        .unwrap();
    assert!(error.contains("supplied parameters"));
    assert!(error.contains("[redacted]"));
    assert!(!error.contains("isolated-fixture-key"));
    fixture.finish();
}

#[test]
fn provider_regression_long_diagnostics_are_redacted_before_utf8_clipping() {
    let api = crate::backend::openrouter::Api::fixture("http://127.0.0.1:1");
    let diagnostic = format!(
        "{}isolated-fixture-key{}",
        "x".repeat(8000),
        "λ".repeat(2000)
    );
    let failure = api.failure(
        &provider_error(&diagnostic, "invalid_request", "tools"),
        400,
    );
    assert!(failure.message.ends_with("[provider diagnostic truncated]"));
    assert!(failure.message.len() < 8300);
    assert!(!failure.message.contains("isolated-fixture"));
    assert_eq!(failure.kind, Kind::Terminal);
}

#[test]
fn rejected_key_diagnostic_is_redacted_before_independent_clipping() {
    let api = crate::backend::openrouter::Api::fixture("http://127.0.0.1:1");
    let detail = format!(
        "{}isolated-fixture-key{}",
        "x".repeat(8000),
        "λ".repeat(2000)
    );
    let value = Value::object([("error", Value::object([("message", Value::string(detail))]))]);
    let failure = api.failure(&value, 401);
    for text in [
        failure.message.as_str(),
        failure.diagnostic.as_deref().unwrap(),
    ] {
        assert!(text.ends_with("[provider diagnostic truncated]"));
        assert!(text.len() < 8300);
        assert!(!text.contains("isolated-fixture"));
    }
    assert_eq!(failure.reason, Some(FailureReason::RejectedKey));
}
