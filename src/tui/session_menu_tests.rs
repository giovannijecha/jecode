use super::*;
use crate::{backend::openrouter::OpenRouter, json::Value, test_support::Directory, tools::Tools};

fn app(home: &Directory, project: &Directory) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, tests::config(project), None)
}

fn seed(app: &App, title: &str) {
    app.archive.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string(title)),
    ]));
    app.agent.as_ref().unwrap().save_session().unwrap();
}

fn delete(app: &mut App, id: &str) {
    let index = app
        .saved_sessions
        .iter()
        .position(|session| session.id == id)
        .unwrap();
    let menu = app.state.selector.as_mut().unwrap();
    menu.selected = menu
        .filtered
        .iter()
        .position(|hit| hit.index == index)
        .unwrap();
    for (code, character, modifiers) in [(68, 4, 4), (13, 13, 0)] {
        app.input(Decoded::Key(terminal::Key {
            code,
            character,
            modifiers,
        }))
        .unwrap();
    }
    app.finish_delete(true).unwrap();
}

fn escape(app: &mut App) -> bool {
    app.input(Decoded::Key(terminal::Key {
        code: 27,
        character: 0,
        modifiers: 0,
    }))
    .unwrap()
}

#[test]
fn escape_from_empty_resume_after_deleting_current_returns_to_composer() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = app(&home, &project);
    seed(&current, "Delete the only conversation");
    current.state.begin_tool_turn();
    current
        .state
        .message(Kind::User, "Delete the only conversation");
    current.state.message(Kind::Assistant, "Completed.");
    current.state.finish_tool_turn();
    let id = current.persistence.as_ref().unwrap().id();
    current.state.editor.insert("kept draft");
    current.open_sessions();
    delete(&mut current, &id);
    assert!(current.saved_sessions.is_empty());
    assert!(current.state.selector.as_ref().unwrap().options.is_empty());
    assert!(!current.state.tool_details.active);

    assert!(!escape(&mut current));
    assert!(current.state.selector.is_none());
    assert!(!current.exit_requested);
    assert_eq!(current.state.editor.text, "kept draft");
    current.poll().unwrap();
    assert!(!current.exit_requested);
    let visible = view::frame(&current.state, "fixture/model", "fixture")
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("kept draft"));
    assert!(
        !visible
            .lines()
            .any(|line| line.trim() == "No saved conversations")
    );
}

#[test]
fn escape_from_initially_empty_resume_returns_to_composer() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = app(&home, &project);
    current.state.editor.insert("kept draft");
    current.open_sessions();
    assert!(current.saved_sessions.is_empty());
    assert!(current.state.selector.as_ref().unwrap().options.is_empty());

    assert!(!escape(&mut current));
    assert!(current.state.selector.is_none());
    assert!(!current.exit_requested);
    assert_eq!(current.state.editor.text, "kept draft");
    current.poll().unwrap();
    assert!(!current.exit_requested);
}

#[test]
fn a_fresh_launch_and_unsent_work_never_count_as_a_session_in_resume() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = app(&home, &project);
    current.state.editor.insert("unsent draft");
    current.state.queue.push("unsent follow-up").unwrap();
    current.persist_input(true);
    current.dispatch("/help".into()).unwrap();
    current.dispatch("/resume".into()).unwrap();
    assert!(current.saved_sessions.is_empty());
    assert!(current.state.selector.as_ref().unwrap().options.is_empty());
    assert!(
        current
            .persistence
            .as_ref()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .is_empty()
    );
    seed(&current, "First sent request");
    current.open_sessions();
    assert_eq!(current.saved_sessions.len(), 1);
    assert_eq!(
        current.saved_sessions[0].id,
        current.persistence.as_ref().unwrap().id()
    );
}

#[test]
fn resume_deletes_current_without_following_temporary_links() {
    use std::fs;
    for case in ["ordinary", "internal", "external"] {
        let home = Directory::new();
        let project = Directory::new();
        let mut current = app(&home, &project);
        seed(&current, case);
        let id = current.persistence.as_ref().unwrap().id();
        let root = current.agent.as_ref().unwrap().temporary_path();
        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        let sentinel = project.path().join("sentinel");
        fs::write(&sentinel, "outside").unwrap();
        match case {
            "internal" => crate::test_support::link_directory(&root, &nested.join("loop")),
            "external" => {
                crate::test_support::link_directory(project.path(), &nested.join("outside"))
            }
            _ => (),
        }
        current.open_sessions();
        delete(&mut current, &id);
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "outside");
        assert!(
            current.saved_sessions.is_empty(),
            "{case}: {:?}",
            current.state.notice.as_ref().map(|n| &n.text)
        );
        assert!(!root.exists());
    }
}

#[test]
fn current_and_last_saved_deletions_keep_resume_open_without_an_empty_replacement_row() {
    let home = Directory::new();
    let project = Directory::new();
    let saved = app(&home, &project);
    seed(&saved, "Other saved conversation");
    let saved_id = saved.persistence.as_ref().unwrap().id();
    drop(saved);
    let mut current = app(&home, &project);
    seed(&current, "Current saved conversation");
    let current_id = current.persistence.as_ref().unwrap().id();
    current.state.editor.insert("kept draft");
    current.state.queue.push("kept follow-up").unwrap();
    current.open_sessions();
    delete(&mut current, &current_id);
    assert!(current.state.selector.is_some());
    assert_eq!(current.saved_sessions.len(), 1);
    assert_eq!(current.saved_sessions[0].id, saved_id);
    assert_ne!(current.persistence.as_ref().unwrap().id(), current_id);
    assert_eq!(current.state.editor.text, "kept draft");
    delete(&mut current, &saved_id);
    assert!(current.state.selector.as_ref().unwrap().options.is_empty());
    assert!(current.saved_sessions.is_empty());
    current.poll().unwrap();
    assert!(current.worker.is_none());
    assert_eq!(
        current
            .state
            .queue
            .messages()
            .first()
            .map(|prompt| prompt.text.as_str()),
        Some("kept follow-up")
    );
    let visible = view::frame(&current.state, "fixture/model", "fixture")
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("No saved conversations"));
    assert!(visible.contains(" Esc close"));
}

#[test]
fn resuming_or_deleting_the_current_conversation_clears_the_last_turn_outcome() {
    use super::feedback::Ending;
    let home = Directory::new();
    let project = Directory::new();
    let saved = app(&home, &project);
    seed(&saved, "Saved conversation");
    let saved_id = saved.persistence.as_ref().unwrap().id();
    drop(saved);
    let mut current = app(&home, &project);
    // A first turn stopped before any output leaves no rows, only its outcome.
    current
        .state
        .notify(Feedback::ending(Ending::Stopped, "1.0s · prompt restored"));
    assert!(current.state.items.is_empty());
    current.resume_session(&saved_id);
    assert_eq!(current.persistence.as_ref().unwrap().id(), saved_id);
    assert!(current.state.ending.is_none(), "after resume");

    current
        .state
        .notify(Feedback::ending(Ending::Failed, "2.0s"));
    current.open_sessions();
    delete(&mut current, &saved_id);
    assert_ne!(current.persistence.as_ref().unwrap().id(), saved_id);
    assert!(
        current.state.ending.is_none(),
        "after deleting the current one"
    );
}

#[test]
fn a_later_key_is_not_searchable_at_the_preview_boundary() {
    let home = Directory::new();
    let project = Directory::new();
    let saved = app(&home, &project);
    seed(&saved, &format!("{} fixture-later-key", "a".repeat(86)));
    drop(saved);
    let mut current = app(&home, &project);
    current
        .archive
        .redactor
        .add_secret("fixture-later-key".into());
    current.open_sessions();
    current
        .input(Decoded::Text("fixture-later".into()))
        .unwrap();
    assert!(current.state.selector.as_ref().unwrap().filtered.is_empty());
}

#[test]
fn short_list_filters_masked_requests_and_slash_accepts_the_displayed_code() {
    let home = Directory::new();
    let project = Directory::new();
    let saved = app(&home, &project);
    seed(&saved, "Review fixture-later-key\n\x1b[31m logs");
    let id = saved.persistence.as_ref().unwrap().id();
    drop(saved);
    let mut current = app(&home, &project);
    // The credential only became known after the request was saved.
    current
        .archive
        .redactor
        .include(crate::redact::Redactor::new("fixture-later-key".into()));
    current.open_sessions();
    let label = current.saved_sessions[0].label();
    let rows = view::frame(&current.state, "fixture/model", "fixture").live;
    assert!(
        rows.iter()
            .any(|row| row.plain().contains("Review [redacted]"))
    );
    assert!(rows.iter().all(|row| !row.plain().contains(['\x1b', '\n'])));
    current
        .input(Decoded::Text("fixture-later-key".into()))
        .unwrap();
    assert!(current.state.selector.as_ref().unwrap().filtered.is_empty());
    assert!(!escape(&mut current));
    current.open_sessions();
    current.input(Decoded::Text(label.to_lowercase())).unwrap();
    let menu = current.state.selector.as_ref().unwrap();
    assert_eq!(menu.filtered.len(), 1);
    assert!(menu.searchable);
    assert!(!escape(&mut current));
    current
        .dispatch(format!("/resume {}", label.to_lowercase()).into())
        .unwrap();
    assert_eq!(current.persistence.as_ref().unwrap().id(), id);
    assert!(current.state.notice.as_ref().unwrap().text.contains(&label));
}
