use super::*;
use crate::{
    backend::unconfigured,
    config::{Settings, Store},
    json::Value,
    session::SessionConfig,
    test_support::{Directory, HttpFixture},
    tools::Tools,
    tui::{Agent, terminal::Key},
};

fn press(app: &mut App, code: u16) {
    app.input(Decoded::Key(Key {
        code,
        modifiers: 0,
        character: 0,
    }))
    .unwrap();
}

fn first_run(directory: &Directory) -> App {
    let agent = Agent::with_backend(
        unconfigured::client("openrouter", None, None, "No configured provider".into()),
        Tools::new(directory.path()).unwrap(),
    );
    let config = SessionConfig {
        store: Store::new(directory.path().join("home")),
        settings: Settings::unconfigured(),
    };
    let mut app = App::new(agent, config, None);
    app.start_setup(Default::default());
    app
}

#[test]
fn failed_activation_does_not_leave_first_run_defaults_on_disk() {
    let directory = Directory::new();
    let mut app = first_run(&directory);
    app.auth_provider = "anthropic";
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    let account = crate::auth::anthropic::Store::fixture_account(home, "fixture-token").unwrap();
    let session = Setup::accounts(&app).session(&account.id).unwrap();
    let mut setup = app.setup.take().unwrap();
    setup.services = Some(Services::for_credential(&session.credential()).unwrap());
    setup.account = Some(account.id);
    setup.model = "fixture-model".into();
    session.sign_out(&Default::default()).unwrap();
    let error = setup.commit(&mut app, Mode::Inspect).unwrap_err();
    assert!(error.contains("signed out"));
    assert!(!app.config.store.path().exists());
    assert!(!app.config.settings.has_model());
    assert!(app.agent.as_ref().unwrap().needs_configuration());
}

#[test]
fn sign_in_refreshes_the_account_picker_before_checking_plan_access() {
    let directory = Directory::new();
    let mut app = first_run(&directory);
    app.input(Decoded::Text("claude".into())).unwrap();
    press(&mut app, 13);
    app.input(Decoded::Text("add".into())).unwrap();
    let mut setup = app.setup.take().unwrap();
    setup.previous.push(app.state.selector.take().unwrap());
    let home = app.config.store.path().parent().unwrap().to_path_buf();
    let account = crate::auth::anthropic::Store::fixture_account(home, "fixture-token").unwrap();
    let session = Setup::accounts(&app).session(&account.id).unwrap();
    session.sign_out(&Default::default()).unwrap();
    let denied = ResultValue::SignIn("anthropic", session.account());
    let error = setup.completed(&mut app, denied).unwrap_err();
    assert!(error.contains("access denied"));
    let menu = app.state.selector.as_ref().unwrap();
    assert_eq!(menu.chosen(), Some(Choice::Account(0)));
    assert_eq!(app.auth_accounts[0].id, account.id);
    assert!(app.job.is_none());
    assert!(!app.config.store.path().exists());
}

#[test]
fn model_tab_returns_to_the_provider_filter_and_discards_the_key() {
    let directory = Directory::new();
    let mut app = first_run(&directory);
    app.input(Decoded::Text("router".into())).unwrap();
    press(&mut app, 13);
    let mut setup = app.setup.take().unwrap();
    setup.key = "isolated-fixture-key".into();
    setup.push(&mut app, Selector::models(&[], false, ""));
    app.setup = Some(setup);
    press(&mut app, 9);
    let menu = app.state.selector.as_ref().unwrap();
    assert_eq!(menu.editor.text, "router");
    assert_eq!(menu.chosen(), Some(Choice::Provider("openrouter")));
    assert!(app.setup.as_ref().unwrap().key.is_empty());
    assert!(!app.config.store.path().exists());
}

#[test]
fn defaults_are_staged_until_mode_and_activated_without_a_prompt() {
    let directory = Directory::new();
    let mut app = first_run(&directory);
    app.input(Decoded::Text("router".into())).unwrap();
    press(&mut app, 13);
    let catalog = crate::json::parse(
        r#"{"data":[{"id":"fixture/chosen","supported_parameters":["tools"]}]}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
        (200, Value::object([("data", Value::object([]))])),
        (200, catalog),
    ]);
    let key = "isolated-fixture-key".to_owned();
    let setup = app.setup.as_mut().unwrap();
    setup.key = key.clone();
    setup.previous.push(app.state.selector.take().unwrap());
    app.job = Some(Job::key(Services::fixture(&fixture.endpoint), key.clone()));
    let start = std::time::Instant::now();
    while app.job.is_some() {
        app.poll_setup();
        assert!(start.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.input(Decoded::Text("chosen".into())).unwrap();
    for step in [3, 4, 5] {
        assert!(!app.config.store.path().exists());
        let menu = app.state.selector.as_ref().unwrap();
        assert!(
            menu.title.starts_with(&format!("{step}/5")),
            "{}",
            menu.title
        );
        if step < 5 {
            press(&mut app, 13);
        }
    }
    press(&mut app, 27);
    press(&mut app, 27);
    assert_eq!(app.state.selector.as_ref().unwrap().editor.text, "chosen");
    press(&mut app, 13);
    press(&mut app, 13);
    app.input(Decoded::Text("full".into())).unwrap();
    assert!(!app.config.store.path().exists());
    press(&mut app, 13);
    assert!(app.setup.is_none());
    assert!(app.state.selector.is_none());
    assert!(app.state.items.is_empty());
    assert!(app.state.notice.is_none());
    assert_eq!(app.archive.model, "fixture/chosen");
    assert_eq!(app.modes.current(), Mode::Full);
    let saved = app.config.store.load().unwrap().unwrap();
    assert_eq!(saved.api_key, key);
    assert_eq!(saved.model, "fixture/chosen");
    assert_eq!(saved.default_mode, Mode::Full);
    assert_eq!(fixture.finish().len(), 2);
}
