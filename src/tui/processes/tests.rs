use super::super::*;
use crate::{
    backend::openrouter::OpenRouter,
    json::Value,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{thread, time::Instant};

mod lifecycle_tests;
mod root_tests;

const ESC: u16 = 27;

fn app(directory: &Directory, fixture: &HttpFixture) -> App {
    let mut app = App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        tests::config(directory),
        None,
    );
    app.state.width = 80;
    app.state.height = 30;
    tests::full_app(app)
}

fn key(app: &mut App, code: u16, modifiers: u8) {
    assert!(
        !app.input(Decoded::Key(terminal::Key {
            code,
            modifiers,
            character: 0
        }))
        .unwrap()
    );
}

fn submit(app: &mut App, value: &str) {
    app.input(Decoded::Text(value.into())).unwrap();
    key(app, 13, 0);
}

#[track_caller]
fn wait_until(app: &mut App, mut done: impl FnMut(&mut App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(app) {
        app.poll().unwrap();
        assert!(
            Instant::now() < deadline,
            "Timed out while {}",
            app.state.status
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn frame(app: &App) -> Vec<String> {
    view::composer_frame(&app.state, "fixture/model", "fixture directory")
        .live
        .iter()
        .map(|line| line.plain())
        .collect()
}

fn exec(id: &str, steps: &[&str], background: bool) -> Value {
    let mut arguments = crate::test_support::execute_args(steps);
    if background && let Value::Object(fields) = &mut arguments {
        fields.insert("wait_ms".into(), Value::number(0));
    }
    tool_call(id, "execute", arguments)
}

fn create(directory: &Directory, name: &str) {
    std::fs::write(directory.path().join(name), "ok").unwrap();
}
