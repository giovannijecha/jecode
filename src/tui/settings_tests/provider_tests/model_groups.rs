use super::*;

fn configure_five_providers(app: &mut App) {
    for id in ["openai-api", "anthropic-api"] {
        app.config
            .settings
            .credentials
            .insert(id.into(), format!("isolated-{id}-key"));
    }
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    crate::auth::openai::Store::fixture_account(home.clone(), "fixture-chatgpt-token").unwrap();
    crate::auth::anthropic::Store::fixture_account(home, "fixture-claude-token").unwrap();
    app.config.store.save(&app.config.settings).unwrap();
}

#[test]
fn model_first_tab_offers_only_configured_methods_and_escape_restores_the_filtered_list() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, interaction_tests::catalog()),
        (200, interaction_tests::catalog()),
    ]);
    let mut app = app(&directory, &fixture);
    configure_five_providers(&mut app);
    app.state.editor.insert("draft stays");
    app.dispatch("/model".into()).unwrap();
    wait(&mut app);
    app.input(Decoded::Text("model-1".into())).unwrap();
    let tab = Decoded::Key(terminal::Key {
        code: 9,
        modifiers: 0,
        character: 0,
    });
    app.input(tab).unwrap();
    let providers = app.state.selector.as_ref().unwrap();
    assert_eq!(
        providers
            .options
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        [
            "OpenRouter",
            "OpenAI API",
            "Anthropic API",
            "OpenAI",
            "Anthropic"
        ]
    );
    app.close_selector();
    assert_eq!(app.state.selector.as_ref().unwrap().editor.text, "model-1");
    app.model_tab().unwrap();
    app.choose(selector::Choice::Provider("openrouter"))
        .unwrap();
    wait(&mut app);
    app.input(Decoded::Text("model-1".into())).unwrap();
    app.input(Decoded::Scroll(1)).unwrap();
    enter(&mut app);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Efforts {
            defaults: false,
            ..
        }
    ));
    app.close_selector();
    let models = app.state.selector.as_ref().unwrap();
    assert_eq!(models.editor.text, "model-1");
    assert_eq!(models.selected, 1);
    app.close_selector();
    assert!(app.state.selector.is_none());
    assert_eq!(app.state.editor.text, "draft stays");
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn openai_api_model_route_shows_supported_efforts_and_applies_high() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        Value::object([(
            "data",
            Value::Array(vec![Value::object([("id", Value::string("gpt-6.1-sol"))])]),
        )]),
    )]);
    let endpoint = fixture.endpoint.strip_suffix("/chat/completions").unwrap();
    let services = crate::backend::Services::from_service(
        crate::backend::openai::Api::fixture_api_key("fixture-api-key", endpoint),
    );
    let mut settings = Settings::new("fixture-router-key".into(), "fixture/model".into()).unwrap();
    settings
        .select_backend("openai-api", "fixture-api-key".into())
        .unwrap();
    settings.model = "gpt-6.1-sol".into();
    let store = Store::new(directory.path().join("config"));
    store.save(&settings).unwrap();
    let agent = Agent::with_backend(
        services.create("gpt-6.1-sol".into()).unwrap(),
        Tools::new(directory.path()).unwrap(),
    );
    let mut app = App::new(agent, SessionConfig { store, settings }, None);
    app.dispatch("/model".into()).unwrap();
    wait(&mut app);
    let models = app.state.selector.as_ref().unwrap();
    let index = models
        .options
        .iter()
        .position(|row| row.name == "gpt-6.1-sol")
        .unwrap();
    app.choose(selector::Choice::Model(index)).unwrap();
    let efforts = app.state.selector.as_ref().unwrap();
    assert!(
        efforts
            .options
            .iter()
            .any(|row| matches!(row.choice, selector::Choice::Effort(Effort::High)))
    );
    assert!(
        efforts
            .options
            .iter()
            .any(|row| matches!(row.choice, selector::Choice::Effort(Effort::Max)))
    );
    app.choose(selector::Choice::Effort(Effort::High)).unwrap();
    assert_eq!(app.agent.as_ref().unwrap().backend_id(), "openai-api");
    assert_eq!(app.agent.as_ref().unwrap().model(), "gpt-6.1-sol");
    assert_eq!(app.agent.as_ref().unwrap().effort(), Effort::High);
    assert_eq!(app.config.settings.effort, Effort::Default);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn unavailable_catalog_still_allows_switching_to_another_configured_provider() {
    for defaults in [false, true] {
        let directory = Directory::new();
        let fixture = HttpFixture::new(vec![if defaults {
            (200, crate::json::parse(r#"{"data":[]}"#).unwrap())
        } else {
            (
                401,
                crate::json::parse(r#"{"error":{"message":"rejected key"}}"#).unwrap(),
            )
        }]);
        let mut app = app(&directory, &fixture);
        configure_five_providers(&mut app);
        if defaults {
            app.dispatch("/settings".into()).unwrap();
            enter(&mut app);
        } else {
            app.dispatch("/model".into()).unwrap();
        }
        wait(&mut app);
        let menu = app.state.selector.as_ref().expect("offer another provider");
        assert!(
            matches!(menu.purpose, selector::Purpose::Providers {defaults: saved} if saved == defaults)
        );
        assert!(app.catalog_services.is_none());
        assert!(app.state.notice.is_some());
        app.input(Decoded::Text("claude".into())).unwrap();
        assert_eq!(
            app.state.selector.as_ref().unwrap().chosen(),
            Some(selector::Choice::Provider("anthropic"))
        );
        app.close_selector();
        assert_eq!(app.state.selector.is_some(), defaults);
        assert_eq!(app.agent.as_ref().unwrap().backend_id(), "openrouter");
        assert_eq!(fixture.finish().len(), 1);
    }
}

#[test]
fn failed_provider_catalog_does_not_capture_a_later_sign_in_escape() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        401,
        crate::json::parse(r#"{"error":{"message":"rejected key"}}"#).unwrap(),
    )]);
    let mut app = app(&directory, &fixture);
    configure_five_providers(&mut app);
    app.dispatch("/model".into()).unwrap();
    wait(&mut app);
    assert!(app.catalog_services.is_none());

    // A sign-in started later must still cancel as a sign-in.
    let (_sender, receiver) = std::sync::mpsc::channel();
    app.auth_updates = Some(receiver);
    app.state.selector = Some(selector::Selector::loading(
        "Continue with ChatGPT",
        "Waiting for ChatGPT sign-in…",
        false,
    ));
    app.close_selector();
    assert!(app.auth_updates.is_none());
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Accounts
    ));
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn cancelling_model_catalog_finishes_the_command() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    configure_five_providers(&mut app);
    app.dispatch("/model".into()).unwrap();
    app.close_selector();
    assert!(app.state.selector.is_none());
    assert!(app.pending_command.is_none());
    drop(fixture);
}

#[test]
fn cancelled_catalog_cannot_change_the_provider_of_a_later_effort_command() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        crate::json::parse(r#"{"data":[{"id":"fixture/api-model"}]}"#).unwrap(),
    )]);
    let mut app = app(&directory, &fixture);
    configure_five_providers(&mut app);
    app.load_catalog_for(
        jobs::CatalogPurpose::Models {
            defaults: false,
            id: None,
        },
        crate::backend::Services::from_service(crate::backend::openai::Api::fixture_api_key(
            "discarded-api-key",
            &fixture.endpoint,
        )),
    );
    wait(&mut app);
    app.close_selector();
    app.dispatch("/effort default".into()).unwrap();
    assert_eq!(app.agent.as_ref().unwrap().backend_id(), "openrouter");
    assert_eq!(app.agent.as_ref().unwrap().model(), "fixture/model");
    assert!(app.catalog_services.is_none());
    assert_eq!(fixture.finish().len(), 1);
}
