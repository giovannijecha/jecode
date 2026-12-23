use super::super::{
    App, Decoded, SessionConfig, selector, terminal,
    tests::{config, finish, wait_until},
    view,
};
use crate::{
    agent::Agent,
    backend::openrouter::OpenRouter,
    json::Value,
    mode::Mode,
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
};

fn app(directory: &Directory, fixture: &HttpFixture) -> App {
    let mut agent = Agent::with_backend(
        Box::new(OpenRouter::fixture(fixture.endpoint.clone())),
        Tools::new(directory.path()).unwrap(),
    );
    let SessionConfig { store, settings } = config(directory);
    store.save(&settings).unwrap();
    agent
        .enable_sessions(store.path().parent().unwrap())
        .unwrap();
    App::new(agent, SessionConfig { store, settings }, None)
}

fn key(app: &mut App, code: u16, modifiers: u8) {
    app.input(Decoded::Key(terminal::Key {
        code,
        modifiers,
        character: 0,
    }))
    .unwrap();
}

fn text(app: &mut App, value: &str) {
    app.input(Decoded::Text(value.into())).unwrap();
}

fn screen(app: &App) -> String {
    view::frame(&app.state, "fixture/model", "directory")
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n")
}

fn notice(app: &App) -> String {
    app.state.notice.as_ref().unwrap().text.clone()
}

fn submit(app: &mut App, command: &str) {
    text(app, command);
    key(app, 13, 0);
}

#[test]
fn exact_mode_opens_its_sheet_and_only_a_choice_changes_the_chip() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    assert!(screen(&app).contains(" Inspect  ─"));
    submit(&mut app, "/mode");
    let rows = screen(&app);
    for fact in [
        "this conversation",
        "new conversations use Inspect",
        "Read project files and consult the web",
        "Edit and run commands as your user",
    ] {
        assert!(rows.contains(fact), "{rows}");
    }
    key(&mut app, 40, 0);
    key(&mut app, 27, 0);
    assert!(app.state.selector.is_none());
    assert_eq!(app.modes.current(), Mode::Inspect);
    submit(&mut app, "/mode full extra");
    assert_eq!(notice(&app), "Usage: /mode [inspect|full]");
    assert_eq!(app.modes.current(), Mode::Inspect);
    submit(&mut app, "/MODE");
    text(&mut app, "2");
    assert_eq!(notice(&app), "Mode: Inspect → Full · this conversation");
    assert!(screen(&app).contains(" Full  ─"));
    submit(&mut app, "/mode");
    let menu = app.state.selector.as_ref().unwrap();
    assert_eq!(menu.selected, 1);
    assert!(matches!(
        menu.chosen(),
        Some(selector::Choice::Mode(Mode::Full))
    ));
    text(&mut app, "1");
    assert_eq!(app.modes.current(), Mode::Inspect);
    assert!(fixture.finish().is_empty());
}

#[test]
fn settings_saves_the_default_without_switching_this_conversation() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "/settings");
    assert!(screen(&app).contains("Default mode"));
    text(&mut app, "4");
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::DefaultMode
    ));
    text(&mut app, "2");
    assert_eq!(
        app.config.store.load().unwrap().unwrap().default_mode,
        Mode::Full
    );
    assert_eq!(app.modes.default_mode(), Mode::Full);
    assert_eq!(app.modes.current(), Mode::Inspect);
    assert_eq!(
        notice(&app),
        "Default mode: Inspect → Full · this conversation stays Inspect"
    );
    let menu = app.state.selector.as_ref().unwrap();
    assert!(matches!(menu.purpose, selector::Purpose::Settings));
    assert_eq!(menu.selected, menu.setting_index(selector::Setting::Mode));
    key(&mut app, 27, 0);
    submit(&mut app, "/new");
    assert_eq!(app.state.mode, Mode::Full);
    assert!(fixture.finish().is_empty());
}

#[test]
fn switching_during_a_stream_applies_to_the_next_tool_call() {
    let directory = Directory::new();
    let (release, gate) = std::sync::mpsc::channel();
    let fixture = HttpFixture::streaming(vec![
        Response::GatedStream {
            head: "data: {\"choices\":[{\"delta\":{\"content\":\"Working.\"},\"finish_reason\":null}]}\n\n".into(),
            tail: concat!(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"late","type":"function","function":{"name":"write","arguments":"{\"path\":\"late.txt\",\"content\":\"late\"}"}}]},"finish_reason":"tool_calls"}]}"#, "\n\ndata: [DONE]\n\n").into(),
            release: gate,
        },
        Response::Json(200, completion("Finished.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "/mode full");
    submit(&mut app, "Write late.txt");
    wait_until(&mut app, |app| {
        app.state
            .items
            .iter()
            .any(|item| matches!(item, crate::tui::state::Item::Streaming { .. }))
    });
    assert!(app.agent.is_none());
    submit(&mut app, "/mode inspect");
    assert_eq!(notice(&app), "Mode: Full → Inspect · from the next call");
    assert!(app.state.queue.is_empty());
    release.send(()).unwrap();
    finish(&mut app);
    let requests = fixture.finish();
    let body = requests[1].body.encode();
    assert!(body.contains("unavailable in Inspect"), "{body}");
    assert!(!directory.path().join("late.txt").exists());
}

#[test]
fn inspect_warns_about_a_running_process_and_manual_stop_still_works() {
    switch_with_process(false);
}

#[test]
#[cfg_attr(
    windows,
    ignore = "requires a host permitting independent process creation"
)]
fn inspect_warns_about_a_persistent_launch_and_manual_stop_still_works() {
    switch_with_process(true);
}

fn switch_with_process(persistent: bool) {
    let directory = Directory::new();
    let (program, args) = if cfg!(windows) {
        (
            "powershell.exe",
            vec!["-NoProfile", "-Command", "Start-Sleep 30"],
        )
    } else {
        ("/bin/sleep", vec!["30"])
    };
    let launch = tool_call(
        "launch",
        "exec",
        Value::object([
            ("executable", Value::string(program)),
            (
                "args",
                Value::Array(args.into_iter().map(Value::string).collect()),
            ),
            ("persistent", Value::Bool(persistent)),
            ("wait_ms", Value::number(300)),
        ]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![launch])),
        (200, completion("Launched.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "/mode full");
    submit(&mut app, "Start the fixture");
    finish(&mut app);
    submit(&mut app, "/mode inspect");
    app.state.width = 44;
    let warning = screen(&app);
    submit(&mut app, "/process");
    let panel = app.state.processes.as_ref().unwrap();
    assert!(
        panel
            .selected_process()
            .is_some_and(|p| p.persistent() == persistent && p.active()),
        "{warning}"
    );
    key(&mut app, 68, 4);
    key(&mut app, 13, 0);
    wait_until(&mut app, |app| {
        app.process_observer
            .processes()
            .unwrap()
            .iter()
            .all(|p| !p.active())
    });
    assert!(warning.contains("1 process keeps Full"), "{warning}");
    assert_eq!(fixture.finish().len(), 2);
}
