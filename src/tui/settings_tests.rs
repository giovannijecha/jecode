use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    effort::Effort,
    json::Value,
    test_support::{Directory, HttpFixture, completion},
    tools::Tools,
};

mod provider_tests;

#[test]
fn a_newly_configured_default_provider_is_available_to_new_conversations() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    crate::auth::openai::Store::fixture_account(home.clone(), "isolated-new-account-access")
        .unwrap();
    let session = crate::auth::openai::Store::new(home)
        .active()
        .unwrap()
        .unwrap();
    app.catalog_services = Some(
        crate::backend::Services::for_credential(&crate::auth::Credential::openai(session))
            .unwrap(),
    );
    app.apply_selection("fixture-chatgpt-default".into(), Effort::Default, true);
    assert_eq!(app.agent.as_ref().unwrap().backend_id(), "openrouter");
    app.dispatch("/new".into()).unwrap();
    assert_eq!(app.agent.as_ref().unwrap().backend_id(), "openai");
    assert_eq!(app.archive.model, "fixture-chatgpt-default");
    assert!(fixture.finish().is_empty());
}

fn app(directory: &Directory, fixture: &HttpFixture) -> App {
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let store = Store::new(directory.path().join("config"));
    store.save(&settings).unwrap();
    App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        SessionConfig { store, settings },
        None,
    )
}
fn enter(app: &mut App) {
    app.input(Decoded::Key(terminal::Key {
        code: 13,
        modifiers: 0,
        character: 13,
    }))
    .unwrap();
}
fn open_key(app: &mut App) {
    app.input(Decoded::Text("5".into())).unwrap();
    enter(app);
}
fn wait(app: &mut App) {
    super::tests::wait_until(app, |app| app.job.is_none() && app.worker.is_none());
}

#[test]
fn model_command_reports_when_no_provider_is_configured() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.config.settings.credentials.clear();
    app.config.settings.api_key.clear();
    app.dispatch("/model".into()).unwrap();
    assert!(app.job.is_none());
    assert!(app.state.selector.is_none());
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("No configured provider")
    );
    assert!(fixture.finish().is_empty());
}

#[test]
fn account_rows_use_tab_and_sign_out_directly_without_repeating() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    crate::auth::openai::Store::fixture_account(home.clone(), "fixture-other").unwrap();
    crate::auth::anthropic::Store::fixture_account(home.clone(), "fixture-token").unwrap();
    let shortcut = |app: &mut App, code, modifiers| {
        app.input(Decoded::Key(terminal::Key {
            code,
            modifiers,
            character: 0,
        }))
        .unwrap();
    };
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("5".into())).unwrap();
    app.input(Decoded::Text("claude".into())).unwrap();
    enter(&mut app);
    let frame = view::frame(&app.state, "fixture/model", "folder");
    let live = frame
        .live
        .iter()
        .map(line::Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(live.contains("Tab usage") && live.contains("Ctrl+D sign out"));
    assert!(!live.contains("fixture-token"));
    shortcut(&mut app, 9, 0);
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("claude.ai/settings/usage")
    );
    assert!(app.job.is_none());
    shortcut(&mut app, 68, 4);
    assert!(app.auth_signing_out);
    shortcut(&mut app, 68, 4);
    wait(&mut app);
    assert!(!app.auth_accounts[0].enabled);
    assert!(
        crate::auth::anthropic::Store::new(home.clone())
            .active()
            .unwrap()
            .is_none()
    );
    shortcut(&mut app, 68, 4);
    assert!(app.job.is_none());
    assert!(
        crate::auth::openai::Store::new(home)
            .active()
            .unwrap()
            .is_some()
    );
    assert_eq!(app.archive.model, "fixture/model");
    assert!(fixture.finish().is_empty());
}

#[test]
fn account_activation_errors_leave_the_filtered_account_list_usable() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    crate::auth::anthropic::Store::fixture_account(home, "fixture-token").unwrap();
    app.open_accounts_for("anthropic");
    app.input(Decoded::Text("fixture".into())).unwrap();
    app.auth_accounts[0].id = "no-longer-saved".into();
    enter(&mut app);
    let menu = app.state.selector.as_ref().unwrap();
    assert_eq!(menu.editor.text, "fixture");
    assert_eq!(menu.chosen(), Some(selector::Choice::Account(0)));
    let frame = view::frame(&app.state, "fixture/model", "folder");
    assert!(
        frame
            .live
            .iter()
            .any(|line| line.plain().contains("not saved"))
    );
    assert!(fixture.finish().is_empty());
}

#[test]
fn validated_key_save_changes_authentication_preserves_context_and_never_displays_the_key() {
    let directory = Directory::new();
    let key = "replacement-fixture-key";
    let fixture = HttpFixture::new(vec![
        (200, Value::object([("data", Value::object([]))])),
        (
            200,
            completion(
                "Echo isolated-fixture-key and replacement-fixture-key",
                vec![],
            ),
        ),
    ]);
    let mut app = app(&directory, &fixture);
    app.state.editor.insert("untouched draft");
    app.dispatch("/settings".into()).unwrap();
    open_key(&mut app);
    app.input(Decoded::Text(key.into())).unwrap();
    let frame = view::frame(&app.state, "fixture/model", "directory");
    assert!(frame.live.iter().all(|line| !line.plain().contains(key)));
    enter(&mut app);
    wait(&mut app);
    assert_eq!(app.state.editor.text, "untouched draft");
    assert_eq!(app.archive.model, "fixture/model");
    assert_eq!(app.config.store.load().unwrap().unwrap().api_key, key);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    app.close_selector();
    app.state.editor.take();
    app.input(Decoded::Text("question".into())).unwrap();
    enter(&mut app);
    wait(&mut app);
    let exported = app.archive.document().encode();
    assert!(!exported.contains(key));
    assert!(!exported.contains("isolated-fixture-key"));
    assert!(
        app.state
            .rows()
            .iter()
            .flatten()
            .all(|line| !line.plain().contains(key))
    );
    let requests = fixture.finish();
    assert!(requests.iter().all(|request| {
        request
            .headers
            .iter()
            .any(|header| header == "Authorization: Bearer replacement-fixture-key")
    }));
}

#[test]
fn a_rejected_key_does_not_replace_saved_settings_or_the_current_client() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("Rejected replacement-fixture-key"))]),
        )]),
    )]);
    let mut app = app(&directory, &fixture);
    app.dispatch("/settings".into()).unwrap();
    open_key(&mut app);
    app.input(Decoded::Text("replacement-fixture-key".into()))
        .unwrap();
    enter(&mut app);
    wait(&mut app);
    assert_eq!(
        app.config.store.load().unwrap().unwrap().api_key,
        "isolated-fixture-key"
    );
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    assert!(app.state.notice.as_ref().unwrap().text.contains("HTTP 401"));
    assert!(
        app.state
            .rows()
            .iter()
            .flatten()
            .all(|line| !line.plain().contains("replacement-fixture-key"))
    );
    assert!(
        super::view::frame(&app.state, "fixture/model", "folder")
            .live
            .iter()
            .any(|line| line.plain().contains("HTTP 401"))
    );
    fixture.finish();
}

#[test]
fn a_missing_tool_finish_event_is_reconciled_from_retained_protocol_results() {
    use crate::test_support::tool_call;
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "read-1",
                    "read",
                    Value::object([("path", Value::string("missing"))]),
                )],
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    let mut agent = app.agent.take().unwrap();
    agent
        .run_turn("read missing file", &mut |event| {
            if !matches!(event, crate::events::Event::ToolFinished { .. }) {
                app.state.event(event);
            }
            Ok(())
        })
        .unwrap();
    app.state.settle_tools(&agent.archive());
    app.state.close_tools();
    let rows = app.state.rows();
    let title = rows
        .iter()
        .flatten()
        .find(|line| line.plain().starts_with("↳ read missing"))
        .unwrap();
    assert!(title.spans.iter().all(|span| span.background.is_none()));
    assert!(title.plain().contains(" · error"));
    assert!(app.state.items.iter().any(|item| matches!(item,
        state::Item::Tool { result: Some(result), .. }
            if result.get("error").and_then(Value::as_str).is_some())));
    assert!(
        view::frame(&app.state, "fixture", "directory")
            .live
            .iter()
            .all(|line| !line.plain().contains("running"))
    );
    app.agent = Some(agent);
    fixture.finish();
}

#[test]
fn settings_remains_open_for_multiple_default_changes_with_updated_values_and_feedback() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, interaction_tests::catalog()),
        (200, interaction_tests::catalog()),
    ]);
    let mut app = app(&directory, &fixture);
    app.state.editor.insert("kept draft");
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("1".into())).unwrap();
    wait(&mut app);
    app.input(Decoded::Text("model-3".into())).unwrap();
    enter(&mut app);
    app.input(Decoded::Text("high".into())).unwrap();
    enter(&mut app);
    assert!(matches!(
        app.state.selector.as_ref().map(|menu| &menu.purpose),
        Some(selector::Purpose::Settings)
    ));
    assert_eq!(app.config.settings.model, "fixture/model-3");
    assert_eq!(app.config.settings.effort, crate::effort::Effort::High);
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("Default model:")
    );
    app.model_tab().unwrap();
    wait(&mut app);
    app.input(Decoded::Text("default".into())).unwrap();
    enter(&mut app);
    let menu = app.state.selector.as_ref().unwrap();
    assert!(matches!(menu.purpose, selector::Purpose::Settings));
    assert_eq!(menu.options[0].fact, "fixture/model-3 · default");
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("Default model:")
    );
    assert_eq!(app.archive.model, "fixture/model");
    assert_eq!(app.state.editor.text, "kept draft");
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn cancelling_settings_children_returns_to_settings_before_closing_the_manager() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.state.editor.insert("kept draft");
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("1".into())).unwrap();
    assert!(app.job.is_some());
    app.close_selector();
    assert!(app.job.is_none());
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    assert_eq!(app.state.selector.as_ref().unwrap().selected, 0);
    open_key(&mut app);
    app.input(Decoded::Text("unsaved-fixture-key".into()))
        .unwrap();
    app.close_selector();
    app.close_selector();
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    assert_eq!(app.state.selector.as_ref().unwrap().selected, 4);
    let displayed = view::frame(&app.state, "fixture/model", "fixture")
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!displayed.contains("unsaved-fixture-key"));
    app.close_selector();
    assert!(app.state.selector.is_none());
    assert_eq!(app.state.editor.text, "kept draft");
    assert_eq!(app.config.settings.api_key, "isolated-fixture-key");
    assert!(fixture.finish().is_empty());
}

#[test]
fn catalog_errors_return_to_settings_but_standalone_model_selection_closes() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            500,
            Value::object([("error", Value::string("Fixture catalog unavailable"))]),
        ),
        (200, interaction_tests::catalog()),
    ]);
    let mut app = app(&directory, &fixture);
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("1".into())).unwrap();
    wait(&mut app);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    assert!(app.state.notice.as_ref().unwrap().text.contains("HTTP 500"));
    app.close_selector();
    app.dispatch("/model fixture/model-1".into()).unwrap();
    wait(&mut app);
    enter(&mut app);
    assert!(app.state.selector.is_none());
    assert_eq!(app.archive.model, "fixture/model-1");
    assert_eq!(fixture.finish().len(), 2);
}
