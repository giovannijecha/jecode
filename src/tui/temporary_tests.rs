use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture},
    tools::Tools,
};
use std::fs;

fn app(home: &Directory, project: &Directory, endpoint: &str) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, tests::config(project), None)
}

fn submit(app: &mut App, text: &str) {
    app.state.editor.replace(text.into());
    app.edited();
    assert!(!app.submit().unwrap());
}

#[test]
fn retired_commands_stay_local_and_cannot_clean_session_files() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&home, &project, &fixture.endpoint);
    let path = app.agent.as_ref().unwrap().temporary_path();
    fs::write(path.join("keep"), "file").unwrap();
    for name in [
        "/init",
        "/tmp clean",
        "/skills",
        "/help",
        "/ask",
        "/process",
        "/settings",
        "/setup",
    ] {
        submit(&mut app, name);
        assert!(
            app.state
                .notice
                .as_ref()
                .unwrap()
                .text
                .contains("Unknown command"),
            "{name}"
        );
        assert!(app.state.selector.is_none());
        assert_eq!(app.state.editor.text, name);
        assert!(app.state.queue.is_empty() && app.worker.is_none());
    }
    assert!(path.join("keep").exists());
    assert!(fixture.finish().is_empty());
}
