use super::*;
use crate::test_support::Directory;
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
fn unsupported_action_fails_before_credentials_or_configuration_are_needed() {
    let directory = Directory::new();
    let context = Context::at(directory.path());
    let command = Manage {
        family: "models",
        action: "endpoints",
        operands: vec!["fixture/model".into()],
        values: vec![("provider", Some("openrouter".into()))],
    };
    assert!(matches!(run(&context, &command), Err(Failure::Usage(_))));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}
