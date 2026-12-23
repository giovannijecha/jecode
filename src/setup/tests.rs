use super::*;
use crate::json::Value;
use crate::test_support::{Directory, HttpFixture};
use std::collections::VecDeque;
use std::fs;

struct Prompts {
    inputs: VecDeque<String>,
    secrets: VecDeque<String>,
    messages: String,
    cancel_sign_in: bool,
}

impl Prompts {
    fn new(inputs: &[&str], secrets: &[&str]) -> Self {
        Self {
            inputs: inputs.iter().map(|text| text.to_string()).collect(),
            secrets: secrets.iter().map(|text| text.to_string()).collect(),
            messages: String::new(),
            cancel_sign_in: false,
        }
    }
}

impl Prompter for Prompts {
    fn message(&mut self, text: &str) -> Result<(), String> {
        self.messages.push_str(text);
        self.messages.push('\n');
        Ok(())
    }
    fn input(&mut self, prompt: &str) -> Result<Option<String>, String> {
        self.messages.push_str(prompt);
        Ok(self.inputs.pop_front())
    }
    fn secret(&mut self, prompt: &str) -> Result<Option<String>, String> {
        self.messages.push_str(prompt);
        Ok(self.secrets.pop_front())
    }

    fn with_sign_in_cancel<T>(
        &mut self,
        operation: impl FnOnce(&mut Self, crate::cancel::Cancellation) -> Result<T, String>,
    ) -> Result<SignIn<T>, String> {
        if self.cancel_sign_in {
            Ok(SignIn::Back)
        } else {
            operation(self, crate::cancel::Cancellation::default()).map(SignIn::Completed)
        }
    }
}

#[test]
fn a_missing_saved_key_is_not_offered_as_reusable() {
    let directory = Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let settings = Settings::selected("openrouter", String::new(), "fixture/model".into()).unwrap();
    let mut ui = Prompts::new(&[], &["/cancel"]);
    configure_with(&store, Some(&settings), &mut ui, "openrouter", |id, key| {
        Services::for_backend(id, key.into())
    })
    .unwrap();
    assert!(ui.messages.contains("OpenRouter API key (hidden):"));
    assert!(!ui.messages.contains("keeps the saved key"));
}

#[test]
fn direct_api_setup_checks_models_and_saves_the_selected_route_without_inference() {
    for provider in ["openai-api", "anthropic-api"] {
        let directory = Directory::new();
        let store = Store::new(directory.path().to_path_buf());
        let catalog = crate::json::parse(
            r#"{"data":[{"id":"fixture-model","display_name":"Fixture model"}],"has_more":false}"#,
        )
        .unwrap();
        let fixture = HttpFixture::new(vec![(200, catalog.clone()), (200, catalog)]);
        let endpoint = fixture.endpoint.trim_end_matches("/chat/completions");
        let key = "isolated-api-setup-key";
        let mut ui = Prompts::new(&["1", "fixture", "1"], &[key]);
        let saved = configure_with(&store, None, &mut ui, provider, |id, entered| {
            Ok(match id {
                "openai-api" => Services::from_service(
                    crate::backend::openai::Api::fixture_api_key(entered, endpoint),
                ),
                "anthropic-api" => Services::from_service(
                    crate::backend::anthropic::Api::fixture_api_key(entered, endpoint),
                ),
                _ => unreachable!(),
            })
        })
        .unwrap()
        .unwrap();
        assert_eq!(saved.default_mode, Mode::Inspect);
        assert_eq!(saved.backend_id, provider);
        assert_eq!(saved.model, "fixture-model");
        assert_eq!(saved.credential_for(provider), Some(key));
        assert_eq!(store.load().unwrap().unwrap().backend_id, provider);
        assert!(!ui.messages.contains(key));
        let requests = fixture.finish();
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|request| request.headers[0].starts_with("GET "))
        );
        assert!(
            requests
                .iter()
                .all(|request| request.headers.iter().any(|header| {
                    header.eq_ignore_ascii_case("authorization: Bearer isolated-api-setup-key")
                }))
        );
    }
}

#[test]
fn direct_api_setup_uses_one_api_label_and_keeps_keys_hidden() {
    for (provider, label) in [
        ("openai-api", "OpenAI API key"),
        ("anthropic-api", "Anthropic API key"),
    ] {
        let directory = Directory::new();
        let store = Store::new(directory.path().to_path_buf());
        let mut ui = Prompts::new(&["inspect"], &["/cancel"]);
        assert!(
            configure_with(&store, None, &mut ui, provider, |_, _| {
                panic!("no provider request after cancellation")
            })
            .unwrap()
            .is_none()
        );
        assert!(ui.messages.contains(&format!("{label} (hidden):")));
        assert!(!ui.messages.contains("API API key"));
        assert!(!store.path().exists());
    }
}

#[test]
fn cancelled_chatgpt_sign_in_returns_to_provider_selection_and_preserves_settings() {
    let directory = Directory::new();
    let store = Store::new(directory.path().join("config.json"));
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/original".into()).unwrap();
    store.save(&settings).unwrap();
    let original = fs::read(store.path()).unwrap();
    let index = backend::available()
        .iter()
        .position(|provider| provider.id == "openai")
        .unwrap()
        .saturating_add(1)
        .to_string();
    let mut ui = Prompts::new(&[&index, "", "/cancel"], &[]);
    ui.cancel_sign_in = true;

    assert!(
        configure(&store, Some(&settings), &mut ui)
            .unwrap()
            .is_none()
    );
    assert_eq!(ui.messages.matches("Providers:").count(), 2);
    assert!(ui.messages.contains("ChatGPT sign-in cancelled"));
    assert!(ui.messages.contains("Setup cancelled"));
    assert_eq!(fs::read(store.path()).unwrap(), original);
}

#[test]
fn provider_selection_explains_auth_methods_and_cancels_without_storage() {
    let index = |id| {
        backend::available()
            .iter()
            .position(|provider| provider.id == id)
            .unwrap()
            .saturating_add(1)
            .to_string()
    };
    let openai = index("openai");
    let anthropic = index("anthropic");
    let mut ui = Prompts::new(&["9", &openai], &[]);
    assert_eq!(choose_provider(&mut ui).unwrap(), Some("openai"));
    assert!(ui.messages.contains("OpenAI · Continue with ChatGPT"));
    assert!(ui.messages.contains("OpenRouter · API key"));
    assert!(ui.messages.contains("OpenAI API · API key"));
    assert!(ui.messages.contains("Anthropic API · API key"));
    assert!(ui.messages.contains("Anthropic · Continue with Claude"));
    let mut claude = Prompts::new(&[&anthropic], &[]);
    assert_eq!(choose_provider(&mut claude).unwrap(), Some("anthropic"));
    let mut cancelled = Prompts::new(&["/cancel"], &[]);
    assert_eq!(choose_provider(&mut cancelled).unwrap(), None);
}

#[test]
fn claude_account_setup_warns_before_browser_prompt_and_cancellation_preserves_config() {
    let directory = Directory::new();
    let store = Store::new(directory.path().join("config"));
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    store.save(&settings).unwrap();
    let original = fs::read(store.path()).unwrap();
    let mut ui = Prompts::new(&["/cancel"], &[]);
    let result = accounts::configure(&store, Some(&settings), &mut ui, "anthropic").unwrap();
    assert!(matches!(result, accounts::Outcome::Finished(None)));
    let warning = ui.messages.find("Anthropic reserves Claude login").unwrap();
    let prompt = ui.messages.find("Continue with Claude").unwrap();
    assert!(warning < prompt);
    assert_eq!(fs::read(store.path()).unwrap(), original);
}

fn key_response() -> Value {
    Value::object([("data", Value::object([]))])
}

fn catalog() -> Value {
    Value::object([(
        "data",
        Value::Array(vec![
            Value::object([
                ("id", Value::string("fixture/no-tools")),
                ("name", Value::string("No tools")),
                ("supported_parameters", Value::Array(vec![])),
            ]),
            Value::object([
                ("id", Value::string("fixture/model")),
                ("name", Value::string("Fixture Model")),
                (
                    "supported_parameters",
                    Value::Array(vec![Value::string("tools")]),
                ),
                (
                    "pricing",
                    Value::object([
                        ("prompt", Value::string("0.000001")),
                        ("completion", Value::string("0.000002")),
                    ]),
                ),
            ]),
        ]),
    )])
}

#[test]
fn guided_setup_validates_searches_saves_and_reopens_without_environment() {
    let directory = Directory::new();
    let store = Store::new(directory.path().join(".jecode"));
    let fixture = HttpFixture::new(vec![(200, key_response()), (200, catalog())]);
    let mut ui = Prompts::new(
        &["", "workspace", "2", "fixture & tools", "9", "1"],
        &["isolated-fixture-key"],
    );
    let saved = configure_with(&store, None, &mut ui, "openrouter", |_, key| {
        crate::config::validate_key(key)?;
        Ok(Services::fixture(&fixture.endpoint))
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        ui.messages
            .matches("Choose 1 for Inspect or 2 for Full.")
            .count(),
        2
    );
    assert_eq!(saved.default_mode, Mode::Full);
    assert_eq!(store.load().unwrap().unwrap().default_mode, Mode::Full);
    assert_eq!(saved.model, "fixture/model");
    assert_eq!(store.load().unwrap().unwrap().model, "fixture/model");
    assert!(!ui.messages.contains("isolated-fixture-key"));
    assert!(ui.messages.contains("$1.00 input / $2.00 output"));
    assert!(!ui.messages.contains("No tools"));
    assert!(ui.messages.contains("Saved."));
    let requests = fixture.finish();
    assert!(requests[0].headers[0].starts_with("GET /key "));
    assert!(
        requests[1].headers[0]
            .contains("supported_parameters=tools&q=fixture%20%26%20tools&limit=10")
    );
    assert!(requests.iter().all(|request| request.body == Value::Null));
    assert!(requests.iter().all(|request| {
        request
            .headers
            .iter()
            .any(|header| header == "Authorization: Bearer isolated-fixture-key")
    }));
}

#[test]
fn cancelling_or_rejecting_a_key_preserves_existing_settings() {
    let directory = Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/original".into()).unwrap();
    store.save(&settings).unwrap();
    let original = fs::read(store.path()).unwrap();
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("Rejected isolated-fixture-key"))]),
        )]),
    )]);
    let mut ui = Prompts::new(
        &[],
        &["invalid whitespace key", "isolated-fixture-key", "/cancel"],
    );
    assert!(
        configure_with(&store, Some(&settings), &mut ui, "openrouter", |_, key| {
            crate::config::validate_key(key)?;
            Ok(Services::fixture(&fixture.endpoint))
        })
        .unwrap()
        .is_none()
    );
    assert_eq!(fs::read(store.path()).unwrap(), original);
    assert!(ui.messages.contains("HTTP 401"));
    assert!(ui.messages.contains("[redacted]"));
    assert!(!ui.messages.contains("isolated-fixture-key"));
    assert!(!ui.messages.contains("invalid whitespace key"));
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn keeping_settings_and_manual_selection_do_not_require_a_catalog() {
    let directory = Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/original".into()).unwrap();
    store.save(&settings).unwrap();
    let fixture = HttpFixture::new(vec![(200, key_response()), (200, key_response())]);
    let mut keep = Prompts::new(&[""], &[""]);
    let saved = configure_with(&store, Some(&settings), &mut keep, "openrouter", |_, _| {
        Ok(Services::fixture(&fixture.endpoint))
    })
    .unwrap()
    .unwrap();
    assert_eq!(saved.model, "fixture/original");
    let mut change = Prompts::new(&["=fixture/new"], &[""]);
    let saved = configure_with(
        &store,
        Some(&settings),
        &mut change,
        "openrouter",
        |_, _| Ok(Services::fixture(&fixture.endpoint)),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.model, "fixture/new");
    assert_eq!(store.load().unwrap().unwrap().model, "fixture/new");
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn catalog_failure_can_be_retried_and_cancelled_without_saving() {
    let directory = Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let fixture = HttpFixture::new(vec![
        (200, key_response()),
        (503, Value::object([])),
        (200, catalog()),
    ]);
    let mut ui = Prompts::new(
        &["full", "fixture", "fixture", "/cancel"],
        &["isolated-fixture-key"],
    );
    assert!(
        configure_with(&store, None, &mut ui, "openrouter", |_, _| Ok(
            Services::fixture(&fixture.endpoint)
        ))
        .unwrap()
        .is_none()
    );
    assert!(!store.path().exists());
    assert!(ui.messages.contains("HTTP 503"));
    assert!(ui.messages.contains("Setup cancelled"));
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn unconfigured_settings_are_not_a_saved_mode_choice() {
    let mut ui = Prompts::new(&["", "full"], &[]);
    assert_eq!(
        choose_mode(Some(&Settings::unconfigured()), &mut ui).unwrap(),
        Some(Mode::Full)
    );
    assert!(ui.inputs.is_empty());
}

#[test]
fn new_setup_explains_modes_and_can_cancel_before_credentials_for_every_provider() {
    for (index, _) in backend::available().iter().enumerate() {
        let directory = Directory::new();
        let store = Store::new(directory.path().join("absent"));
        let mut ui = Prompts::new(&[&(index + 1).to_string(), "/cancel"], &[]);
        assert!(configure(&store, None, &mut ui).unwrap().is_none());
        assert!(ui.messages.contains("Default mode for new conversations:"));
        assert!(
            ui.messages
                .contains(&format!("1. Inspect · {}", Mode::Inspect.fact()))
        );
        assert!(
            ui.messages
                .contains(&format!("2. Full · {}", Mode::Full.fact()))
        );
        assert!(
            ui.messages
                .contains("Choose a mode (1 or 2; /cancel leaves unchanged): ")
        );
        assert!(ui.messages.contains("Setup cancelled"));
        assert!(!ui.messages.contains("Enter opens your browser"));
        assert!(!ui.messages.contains("(hidden)"));
        assert!(!store.path().parent().unwrap().exists());
    }
}

#[test]
fn eof_at_first_prompt_leaves_no_directory_or_config() {
    let directory = Directory::new();
    let store = Store::new(directory.path().join("absent"));
    let mut ui = Prompts::new(&[], &[]);
    assert!(
        configure_with(&store, None, &mut ui, "openrouter", |_, _| panic!(
            "no API request after cancellation"
        ))
        .unwrap()
        .is_none()
    );
    assert!(!store.path().parent().unwrap().exists());
}

#[test]
fn setup_keeps_preferences_across_key_and_model_changes() {
    let directory = Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let mut settings =
        Settings::new("isolated-fixture-key".into(), "fixture/original".into()).unwrap();
    settings.auto_compact = 42;
    settings.default_mode = Mode::Full;
    store.save(&settings).unwrap();
    let fixture = HttpFixture::new(vec![(200, key_response()), (200, key_response())]);
    for (inputs, model) in [
        (&["=fixture/new"][..], "fixture/new"),
        (&[""][..], "fixture/original"),
    ] {
        let mut ui = Prompts::new(inputs, &["replacement-fixture-key"]);
        let saved = configure_with(&store, Some(&settings), &mut ui, "openrouter", |_, _| {
            Ok(Services::fixture(&fixture.endpoint))
        })
        .unwrap()
        .unwrap();
        assert_eq!(saved.model, model);
        assert_eq!(saved.default_mode, Mode::Full);
        assert!(!ui.messages.contains("Choose a mode"));
        assert_eq!(saved.auto_compact, 42);
        assert_eq!(store.load().unwrap().unwrap().auto_compact, 42);
    }
    assert_eq!(fixture.finish().len(), 2);
}
