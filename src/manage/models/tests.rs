use super::*;
use crate::test_support::{Directory, HttpFixture};
use std::fs;

#[test]
fn context_report_distinguishes_catalog_windows_from_budgets() {
    use crate::backend::Limits;
    let (account, account_text) = describe_context(
        ModelContext {
            default_window: Some(272_000),
            max_window: Some(872_000),
            limits: Limits::new(872_000, None),
        },
        80,
    );
    let (api, text) = describe_context(
        ModelContext {
            default_window: Some(1_050_000),
            max_window: Some(1_050_000),
            limits: Limits {
                context: 1_050_000,
                input: Some(922_000),
                output: Some(128_000),
            },
        },
        90,
    );
    let tokens = |context: &Value, key| context.get(key).and_then(Value::as_usize);
    assert_eq!(tokens(&account, "default_window"), Some(272_000));
    assert_eq!(tokens(&account, "max_window"), Some(872_000));
    assert_eq!(tokens(&account, "initial_window"), Some(872_000));
    assert_eq!(tokens(&account, "usable_input_tokens"), Some(872_000));
    assert_eq!(tokens(&account, "auto_compact_at_tokens"), Some(697_600));
    assert_eq!(account.get("max_output_tokens"), Some(&Value::Null));
    assert_eq!(tokens(&api, "usable_input_tokens"), Some(922_000));
    assert_eq!(tokens(&api, "auto_compact_at_tokens"), Some(829_800));
    assert_eq!(tokens(&api, "max_output_tokens"), Some(128_000));
    assert_eq!(
        account_text,
        "\nContext:  default 272000 · maximum 872000 · initial 872000\nInput:    usable 872000 · auto-compact at 697600 (80%)"
    );
    assert!(
        text.ends_with(
            "\nInput:    usable 922000 · auto-compact at 829800 (90%)\nOutput:   maximum 128000"
        ),
        "{text}"
    );
}

#[test]
fn endpoint_listing_uses_tui_compatibility_without_a_model_request() {
    let fixture = HttpFixture::new(vec![(
        200,
        crate::json::parse(
            r#"{"data":{"endpoints":[
                {"tag":"tools-and-reasoning","provider_name":"First","supported_parameters":["tools","reasoning"]},
                {"tag":"tools-only","provider_name":"Second","supported_parameters":["tools"]},
                {"tag":"no-tools","provider_name":"Third","supported_parameters":["reasoning"]}
            ]}}"#,
        )
        .unwrap(),
    )]);
    let services = Services::fixture(&fixture.endpoint);
    let report = endpoints(&services, "fixture/model").unwrap();
    let rows = report
        .value
        .get("endpoints")
        .and_then(Value::as_array)
        .unwrap();
    let row = |id: &str| {
        rows.iter()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
            .unwrap()
    };
    assert_eq!(
        row("tools-and-reasoning").get("compatible"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row("tools-and-reasoning").get("reasoning_compatible"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row("tools-only").get("compatible"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row("tools-only").get("reasoning_compatible"),
        Some(&Value::Bool(false))
    );
    assert_eq!(row("no-tools").get("compatible"), Some(&Value::Bool(false)));
    assert_eq!(
        row("no-tools").get("reasoning_compatible"),
        Some(&Value::Bool(false))
    );
    assert!(report.text.contains("--routing auto"));
    assert!(report.text.contains("--routing ENDPOINT_ID"));
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].headers[0].starts_with("GET /models/fixture/model/endpoints "));
}

#[test]
fn incompatible_provider_fails_before_credentials_or_configuration_are_needed() {
    let directory = Directory::new();
    let context = Context::at(directory.path());
    let command = Manage {
        family: "models",
        action: "endpoints",
        operands: vec!["fixture/model".into()],
        values: vec![("provider", Some("openai-api".into()))],
    };
    match run(&context, &command) {
        Err(Failure::Usage(error)) => assert!(error.contains("only for openrouter"), "{error}"),
        _ => panic!("OpenAI API should not offer OpenRouter endpoint routing"),
    }
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}
