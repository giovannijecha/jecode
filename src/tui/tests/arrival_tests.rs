//! A question that arrives while the draft is typed in
//! leaves the rest of that typing to the draft.
use super::*;
use crate::{
    ask::Request,
    tui::{keys::Decoded, terminal::Key},
};

fn key(app: &mut App, code: u16) {
    app.input(Decoded::Key(Key {
        code,
        modifiers: 0,
        character: 0,
    }))
    .unwrap();
}

fn text(app: &mut App, value: &str) {
    app.input(Decoded::Text(value.into())).unwrap();
}

fn app(directory: &Directory, home: &Directory, fixture: &HttpFixture) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, config(directory), None)
}

fn single() -> Request {
    let arguments = json::parse(
        r#"{"questions":[{"id":"scope","title":"Scope","question":"Which rows?",
        "options":[{"id":"open","label":"Open rows"},{"id":"all","label":"All rows"}]}]}"#,
    )
    .unwrap();
    Request::parse("waiting", &arguments).unwrap()
}

#[test]
fn a_question_arriving_mid_typing_answers_nothing_until_a_deliberate_key() {
    let (directory, home) = (Directory::new(), Directory::new());
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &home, &fixture);
    text(&mut app, "fix bu");
    assert!(app.question_observer.begin(single()).unwrap());
    app.refresh_question();
    let panel = app.state.ask_panel.as_ref().unwrap();
    assert!(panel.guard.is_some());
    assert_eq!(panel.entry().row, usize::MAX, "nothing is focused");
    // The rest of the typing, a digit and Enter included, stays the draft's.
    app.warn("Insertion rejected");
    for typed in ["g", " ", "2"] {
        text(&mut app, typed);
    }
    assert!(app.state.notice.is_none());
    key(&mut app, 8);
    text(&mut app, "3");
    key(&mut app, 13);
    assert_eq!(app.state.editor.text, "fix bug 3");
    assert!(app.state.question.is_some(), "nothing was answered");
    let panel = app.state.ask_panel.as_ref().unwrap();
    assert!(panel.entry().picked.is_empty() && !panel.entry().other);
    assert!(panel.entry().editor.text.is_empty());

    // A digit is free text. Only a deliberate Enter submits it.
    app.state
        .ask_panel
        .as_mut()
        .unwrap()
        .guard
        .as_mut()
        .unwrap()
        .quiet();
    key(&mut app, 13);
    assert!(
        app.state.question.is_some(),
        "Enter with no focus chooses nothing"
    );
    text(&mut app, "2");
    assert!(app.state.question.is_some());
    key(&mut app, 13);
    assert!(app.state.question.is_none());
    assert_eq!(app.state.editor.text, "fix bug 3");
}

#[test]
fn an_arrow_lifts_the_question_guard_at_once() {
    let (directory, home) = (Directory::new(), Directory::new());
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &home, &fixture);
    text(&mut app, "draft");
    assert!(app.question_observer.begin(single()).unwrap());
    app.refresh_question();
    key(&mut app, 40);
    assert!(app.state.ask_panel.as_ref().unwrap().guard.is_none());
    assert_eq!(app.state.ask_panel.as_ref().unwrap().entry().row, 0);
    key(&mut app, 13);
    assert!(app.state.question.is_none());
    assert_eq!(app.state.editor.text, "draft");
}

#[test]
fn a_question_after_a_sent_or_idle_draft_has_no_typing_guard() {
    let (directory, home) = (Directory::new(), Directory::new());
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &home, &fixture);
    assert!(app.question_observer.begin(single()).unwrap());
    app.refresh_question();
    let panel = app.state.ask_panel.as_ref().unwrap();
    assert!(panel.guard.is_none());
    assert_eq!(panel.entry().row, 0, "the first choice is focused");
    key(&mut app, 13);
    assert!(app.state.question.is_none());
}
