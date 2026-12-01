use super::*;
use crate::backend::openai::{Api, OpenAi};
use crate::test_support::Response;

fn response(text: &str, input: usize, output: usize) -> Response {
    let answer = Value::object([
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
                                ("text", Value::string(text)),
                            ])]),
                        ),
                    ])]),
                ),
                (
                    "usage",
                    Value::object([
                        ("input_tokens", Value::number(input)),
                        ("output_tokens", Value::number(output)),
                        ("total_tokens", Value::number(input + output)),
                    ]),
                ),
            ]),
        ),
    ]);
    Response::Stream(vec![(
        std::time::Duration::ZERO,
        format!("data: {}\n\n", answer.encode()),
    )])
}

#[test]
fn openai_api_key_usage_has_a_documented_window_after_catalog_discovery() {
    let directory = Directory::new();
    let catalog = crate::json::parse(r#"{"data":[{"id":"gpt-6.2-sol"}]}"#).unwrap();
    let fixture = HttpFixture::streaming(vec![
        Response::Json(200, catalog),
        response("Done.", 275_000, 11_600),
    ]);
    let api = Api::fixture_api_key(
        "isolated-fixture-api-key",
        fixture.endpoint.trim_end_matches("/chat/completions"),
    );
    let client = OpenAi::with_api(api, "gpt-6.2-sol".into()).unwrap();
    let mut agent = Agent::new(client, Tools::new(directory.path()).unwrap());
    let (result, trace) = trace(&mut agent, "Inspect.");
    result.unwrap();
    let status = agent.context_status();
    assert_eq!(status.tokens, Some(286_600));
    assert_eq!(status.capacity, Some(922_000));
    assert_eq!(status.percent(), Some(31));
    let limits = agent.client.known_limits().unwrap();
    assert_eq!(limits.context, 1_050_000);
    assert_eq!(agent.context.budget(limits, status.auto_compact), 737_600);
    assert_eq!(agent.context.budget(limits, 99), 912_780);
    assert_eq!(agent.client.context_fallback(), None);
    assert!(
        trace
            .iter()
            .any(|(_, status)| status.tokens == Some(286_600))
    );
    let requests = fixture.finish();
    assert!(requests[0].headers[0].starts_with("GET /models "));
    assert!(requests[1].headers[0].starts_with("POST /responses "));
    // The input budget doesn't lower the documented output allowance.
    assert_eq!(
        requests[1]
            .body
            .get("max_output_tokens")
            .and_then(Value::as_usize),
        Some(128_000)
    );
}

#[test]
fn chatgpt_uses_the_maximum_until_a_context_rejection() {
    for rejected in [false, true] {
        let directory = Directory::new();
        let catalog = crate::json::parse(
            r#"{"models":[{"slug":"gpt-6.2-sol","visibility":"list","context_window":500000,"max_context_window":872000}]}"#,
        )
        .unwrap();
        let mut responses = vec![Response::Json(200, catalog)];
        if rejected {
            responses.extend([
                Response::Json(400, crate::json::parse(
                    r#"{"error":{"code":"context_length_exceeded","message":"Context length exceeded"}}"#,
                ).unwrap()),
                response("Earlier observations summarized.", 600, 5),
                response("Done.", 6_000, 2),
            ]);
        } else {
            responses.push(response("Done.", 560_000, 2));
        }
        let fixture = HttpFixture::streaming(responses);
        let api = Api::fixture(
            crate::auth::openai::Session::fixture("isolated-fixture-token"),
            fixture.endpoint.trim_end_matches("/chat/completions"),
        );
        let client = OpenAi::with_api(api, "gpt-6.2-sol".into()).unwrap();
        client.services().catalog().unwrap();
        let mut agent = Agent::new(client, Tools::new(directory.path()).unwrap());
        let limits = agent.client.known_limits().unwrap();
        assert_eq!(agent.context.budget(limits, AUTO_COMPACT_DEFAULT), 697_600);
        assert_eq!(agent.context_status().capacity, Some(872_000));

        // Model signed output is measured separately from text bytes. Seed a
        // long exchange without allocating or sending megabytes of fixture text.
        let origin = agent.identity();
        for _ in 0..5 {
            let mut answer = assistant("Earlier synthetic reply. ".repeat(120));
            crate::conversation::stamp(&mut answer, &origin);
            crate::conversation::record_output_tokens(&mut answer, Some(110_000));
            agent.messages.lock().unwrap().extend([
                Value::object([
                    ("role", Value::string("user")),
                    ("content", Value::string("Review earlier observations.")),
                ]),
                answer,
            ]);
        }
        let before = agent.messages.lock().unwrap().clone();
        assert!((500_001..697_600).contains(&agent.locked_estimate()));
        let (result, observed) = trace(&mut agent, "Continue.");
        result.unwrap();
        assert_eq!(agent.messages.lock().unwrap()[..before.len()], before);
        let requests = fixture.finish();
        // No proactive compaction above the old default. Account requests
        // still don't set the public API's max_output_tokens field.
        assert!(
            requests[1]
                .body
                .encode()
                .contains("Earlier synthetic reply.")
        );
        assert!(
            requests
                .iter()
                .all(|request| request.body.get("max_output_tokens").is_none())
        );
        if rejected {
            let discarded = observed
                .iter()
                .position(|(label, _)| *label == "discarded")
                .unwrap();
            assert!(
                observed[..discarded]
                    .iter()
                    .all(|(label, _)| *label != "maintenance")
            );
            assert!(
                observed[discarded..]
                    .iter()
                    .any(|(label, _)| *label == "compacted")
            );
            assert!(
                requests
                    .last()
                    .unwrap()
                    .body
                    .encode()
                    .contains("Earlier observations summarized.")
            );
            assert_eq!(agent.context.ceiling, Some(500_000));
            assert_eq!(agent.context_status().capacity, Some(500_000));
            assert_eq!(agent.context.budget(limits, AUTO_COMPACT_DEFAULT), 400_000);
        } else {
            assert_eq!(requests.len(), 2);
            assert_eq!(agent.context.ceiling, None);
            assert_eq!(agent.context_status().capacity, Some(872_000));
        }
    }
}
