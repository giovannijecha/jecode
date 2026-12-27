use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    effort::Effort,
    json::Value,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{thread, time::Instant};

mod command_tests;
mod selection_tests;
mod single_tests;

// Persistence scenarios include multiple requests and durable tool/session
// checkpoints. Their deadline bounds a stall, not interactive latency.
const FIXTURE_WAIT: Duration = Duration::from_secs(30);

fn app(home: &Directory, directory: &Directory, endpoint: &str) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, tests::config(directory), None)
}

fn submit(app: &mut App, text: &str) {
    app.state.editor.replace(text.into());
    app.edited();
    assert!(!app.submit().unwrap());
}
fn finish(app: &mut App) {
    let deadline = Instant::now() + FIXTURE_WAIT;
    while app.worker.is_some() {
        app.poll().unwrap();
        if app.worker.is_none() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Persistence fixture did not finish within {FIXTURE_WAIT:?}; status: {}",
            app.state.status
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn journal(home: &Directory, current: &App) -> std::path::PathBuf {
    let bucket = std::fs::read_dir(home.path().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    bucket
        .join(current.persistence.as_ref().unwrap().id())
        .join("session.jsonl")
}

fn saved_exchange(app: &App) {
    for (role, content) in [("user", "Earlier request"), ("assistant", "Earlier answer")] {
        app.archive.messages.lock().unwrap().push(Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(content)),
        ]));
    }
    app.agent.as_ref().unwrap().save_session().unwrap();
}

#[test]
fn a_wheel_event_after_resume_targets_the_incoming_conversation_before_its_first_frame() {
    let home = Directory::new();
    let directory = Directory::new();
    let new_app = || app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    let saved = new_app();
    saved
        .archive
        .messages
        .lock()
        .unwrap()
        .extend(measurement_tests::mixed_messages(5));
    saved.agent.as_ref().unwrap().save_session().unwrap();
    let id = saved.persistence.as_ref().unwrap().id();
    drop(saved);
    let mut resumed = new_app();
    let draw = |app: &mut App| {
        app.renderer
            .update(&app.state, "fixture", "folder", Instant::now())
    };
    draw(&mut resumed);
    resumed.resume_session(&id);
    resumed.input(Decoded::Scroll(-3)).unwrap();
    for _ in 0..100 {
        draw(&mut resumed);
        if !resumed.renderer.needs_draw(&resumed.state, Instant::now()) {
            break;
        }
    }
    assert!(resumed.renderer.reading());
}

#[test]
fn failed_submit_keeps_the_turn_ready_and_retry_sends_the_request_once() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Retried", vec![]))]);
    let mut current = app(&home, &directory, &fixture.endpoint);
    saved_exchange(&current);
    current.state.editor.replace("Retry this request".into());
    current.persist_input(true);
    let path = journal(&home, &current);
    let original = std::fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&path, readonly).unwrap();
    let result = current.submit();
    std::fs::set_permissions(&path, original).unwrap();
    assert!(!result.unwrap());
    assert!(current.worker.is_none());
    assert!(!current.persistence.as_ref().unwrap().active());
    assert_eq!(current.state.editor.text, "Retry this request");
    assert!(current.state.queue.paused.is_none());
    assert_eq!(current.archive.messages.lock().unwrap().len(), 3);
    current.submit().unwrap();
    finish(&mut current);
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    let messages = requests[0]
        .body
        .get("messages")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| {
                message.get("content").and_then(Value::as_str) == Some("Retry this request")
            })
            .count(),
        1
    );
}

#[test]
fn failed_queued_preparation_returns_unsent_work_in_order() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    saved_exchange(&current);
    current.state.queue.push("first queued").unwrap();
    current.state.editor.replace("current draft".into());
    current.persist_input(true);
    let path = journal(&home, &current);
    let original = std::fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&path, readonly).unwrap();
    let result = current.poll();
    std::fs::set_permissions(&path, original).unwrap();
    assert!(result.unwrap());
    assert!(current.worker.is_none());
    assert!(current.state.queue.messages().is_empty());
    assert_eq!(current.archive.messages.lock().unwrap().len(), 3);
    assert_eq!(current.state.editor.text, "first queued");
    assert_eq!(
        current.state.queue.pending(),
        Some(("current draft".into(), true))
    );
    current.persist_input(true);
    let saved = current.persistence.as_ref().unwrap().snapshot();
    assert_eq!(saved.input.draft.text, current.state.editor.text);
    assert!(!saved.pending.active);
}

#[test]
fn fresh_launch_is_empty_and_filtered_resume_restores_tools_local_details_and_unsent_work() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Inspecting",
                vec![tool_call(
                    "write",
                    "write",
                    Value::object([
                        ("path", Value::string("file.txt")),
                        ("content", Value::string("original")),
                    ]),
                )],
            ),
        ),
        (200, completion("Answer preserved", vec![])),
    ]);
    let mut first = app(&home, &directory, &fixture.endpoint);
    submit(&mut first, "First saved request");
    finish(&mut first);
    submit(&mut first, "/export");
    first.apply_selection("fixture/other".into(), Effort::High, false);
    first
        .state
        .editor
        .replace("original β draft\nsecond line".into());
    first.state.editor.cursor = 5;
    first.state.queue.push("queued").unwrap();
    first.persist_input(true);
    let id = first.persistence.as_ref().unwrap().id();
    drop(first);
    assert_eq!(fixture.finish().len(), 2);
    std::fs::write(directory.path().join("file.txt"), "changed after save").unwrap();
    let mut resumed = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    assert!(resumed.state.items.is_empty());
    assert_eq!(resumed.archive.messages.lock().unwrap().len(), 1);
    let code = resumed.persistence.as_ref().unwrap().store().code_for(&id);
    submit(&mut resumed, "/resume");
    assert_eq!(resumed.saved_sessions[0].label(), format!("#{code}"));
    assert!(matches!(
        resumed.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Sessions { .. }
    ));
    assert!(resumed.state.selector.as_ref().unwrap().searchable);
    resumed.input(Decoded::Text(code.clone())).unwrap();
    resumed
        .input(Decoded::Key(terminal::Key {
            code: 13,
            modifiers: 0,
            character: 0,
        }))
        .unwrap();
    assert_eq!(resumed.persistence.as_ref().unwrap().id(), id);
    assert_eq!(resumed.archive.model, "fixture/other");
    assert_eq!(resumed.state.effort, "high");
    assert_eq!(resumed.config.settings.model, "fixture/model");
    assert_eq!(resumed.state.editor.text, "original β draft\nsecond line");
    assert_eq!(resumed.state.editor.cursor, 5);
    // A queued message returns paused and never sends itself.
    assert_eq!(resumed.state.queue.pending(), Some(("queued".into(), true)));
    assert!(resumed.state.queue.messages().is_empty());
    assert!(resumed.worker.is_none());
    resumed.poll().unwrap();
    assert!(resumed.worker.is_none());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("file.txt")).unwrap(),
        "changed after save"
    );
    assert!(resumed.state.items.iter().any(|item| matches!(item, state::Item::Tool { name, result: Some(_), last: Some(true), .. } if name == "write")));
    assert!(resumed.persistence.as_ref().unwrap().snapshot().records().iter().any(|record| matches!(record, crate::sessions::Record::Local { command, .. } if command == "/export")));
    let rows = resumed
        .state
        .rows()
        .into_iter()
        .flatten()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rows.contains("Answer preserved"));
    assert!(rows.contains("file.txt"), "{rows}");
    let document = resumed.persistence.as_ref().unwrap().snapshot();
    let change = document
        .events
        .iter()
        .find(|event| {
            event.get("type").and_then(Value::as_str) == Some("tool_change")
                && event.get("tool_call_id").and_then(Value::as_str) == Some("write")
        })
        .and_then(|event| event.get("change"))
        .unwrap();
    let original = crate::file_change::Change::between(None, "original").unwrap();
    assert_eq!(change, &original.value());
    assert!(
        resumed
            .state
            .items
            .iter()
            .filter_map(|item| match item {
                state::Item::Tool { presentation, .. } => Some(presentation),
                _ => None,
            })
            .all(|presentation| presentation.duration().is_none())
    );
    assert!(!rows.contains("[restored tool"));
    assert!(!rows.contains("Saved JECODE-SESSION-"));
    assert!(!rows.contains("Resumed "));
    assert!(
        !rows
            .lines()
            .any(|line| line.trim() == format!("/resume {id}"))
    );
    assert!(
        resumed
            .archive
            .document()
            .encode()
            .contains("Saved JECODE-SESSION-")
    );
    assert!(
        !resumed
            .archive
            .document()
            .encode()
            .contains("original β draft")
    );
}

#[test]
fn horizontal_navigation_marks_the_saved_draft_cursor_dirty() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    current.continue_draft("ab", true);
    current.persist_input(true);
    assert!(!current.input_dirty);
    current.edit_draft(terminal::Key {
        code: 37,
        modifiers: 0,
        character: 0,
    });
    assert_eq!(current.state.editor.cursor, 1);
    assert!(current.input_dirty);
}

#[test]
fn session_search_uses_existing_selector_and_escape_preserves_draft_and_cursor() {
    let home = Directory::new();
    let directory = Directory::new();
    for index in 0..10 {
        let mut seed = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
        seed.agent
            .as_mut()
            .unwrap()
            .prepare_turn(format!("Saved task {index}"))
            .unwrap();
        drop(seed);
    }
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    current.state.editor.replace("unfinished è draft".into());
    current.state.editor.cursor = 3;
    current.open_sessions();
    assert_eq!(current.saved_sessions.len(), 10);
    assert!(current.state.selector.as_ref().unwrap().searchable);
    current.input(Decoded::Text("TASK 9".into())).unwrap();
    assert_eq!(current.state.selector.as_ref().unwrap().filtered.len(), 1);
    assert_eq!(current.state.editor.text, "unfinished è draft");
    current.state.width = 40;
    current.state.height = 5;
    let frame = view::frame(&current.state, &current.archive.model, "project");
    let lines = frame
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>();
    let menu = current.state.selector.as_ref().unwrap();
    let selected = &current.saved_sessions[menu.filtered[0].index];
    assert_eq!(selected.preview, "Saved task 9");
    assert!(lines.iter().any(|line| line.contains(&selected.label())));
    current
        .input(Decoded::Key(terminal::Key {
            code: 27,
            modifiers: 0,
            character: 0,
        }))
        .unwrap();
    assert!(current.state.selector.is_none());
    assert_eq!(current.state.editor.text, "unfinished è draft");
    assert_eq!(current.state.editor.cursor, 3);
    assert_eq!(current.archive.messages.lock().unwrap().len(), 1);
}

#[test]
fn resume_rejects_another_folder_and_new_transfers_only_unsent_input() {
    let home = Directory::new();
    let a = Directory::new();
    let b = Directory::new();
    let mut first = app(&home, &a, "http://127.0.0.1:1/chat/completions");
    first
        .agent
        .as_mut()
        .unwrap()
        .prepare_turn("Session in folder A")
        .unwrap();
    let id = first.persistence.as_ref().unwrap().id();
    drop(first);
    let mut other = app(&home, &b, "http://127.0.0.1:1/chat/completions");
    other.open_sessions();
    assert!(other.saved_sessions.is_empty());
    other.resume_session(&id);
    assert_eq!(other.archive.messages.lock().unwrap().len(), 1);
    assert!(matches!(
        other.state.notice.as_ref(),
        Some(notice) if matches!(notice.kind, Kind::Error)
    ));
    other.state.editor.replace("saved draft".into());
    other.state.queue.push("next request").unwrap();
    other.capture_input();
    let old = other.persistence.as_ref().unwrap().clone();
    other.dispatch("/new".into()).unwrap();
    assert_ne!(other.persistence.as_ref().unwrap().id(), old.id());
    assert!(!old.snapshot().input.meaningful());
    let input = other.persistence.as_ref().unwrap().snapshot().input;
    assert_eq!(input.draft.text, "saved draft");
    assert_eq!(input.queued, ["next request"]);
    assert!(
        other
            .archive
            .document()
            .encode()
            .contains("New conversation")
    );
    assert!(
        !other
            .archive
            .document()
            .encode()
            .contains("Session in folder A")
    );
}

#[test]
fn typing_clear_one_key_at_a_time_preserves_the_saved_draft() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    saved_exchange(&current);
    current.state.editor.replace("unsent draft".into());
    current.persist_input(true);
    let old = current.persistence.as_ref().unwrap().id();
    current.state.editor.replace("/".into());
    current.edited();
    current.capture_input();
    for key in ["c", "l", "e", "a", "r"] {
        current.continue_draft(key, true);
        current.capture_input();
    }
    assert!(!current.submit().unwrap());
    let next = current.persistence.as_ref().unwrap();
    assert_ne!(next.id(), old);
    assert_eq!(current.state.editor.text, "unsent draft");
    assert_eq!(
        next.store().read(&next.id()).unwrap().input.draft.text,
        "unsent draft"
    );
}

#[test]
fn typing_new_does_not_overwrite_a_saved_draft_with_the_command() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut current = app(&home, &directory, &fixture.endpoint);
    saved_exchange(&current);
    current.state.editor.replace("unsent β draft".into());
    current.state.editor.cursor = 2;
    current.persist_input(true);
    let old = current.persistence.as_ref().unwrap().clone();
    let store = old.store();
    let saved = store.read(&old.id()).unwrap().input.draft;
    assert_eq!(saved.text, "unsent β draft");
    // Replace the field with a slash command and capture the input between
    // keystrokes, as the real loop does before waiting for Enter.
    current.state.editor.replace("/".into());
    current.edited();
    current.capture_input();
    current.continue_draft("new", true);
    current.persist_input(true);
    assert_eq!(store.read(&old.id()).unwrap().input.draft, saved);
    assert!(!current.submit().unwrap());

    let next = current.persistence.as_ref().unwrap().id();
    assert_ne!(next, old.id());
    assert_eq!(current.state.editor.text, saved.text);
    assert_eq!(current.state.editor.cursor, saved.cursor);
    // The successor must be readable before exit or a new turn: the source
    // is already cleared and otherwise the only remaining copy is in memory.
    assert_eq!(store.read(&next).unwrap().input.draft, saved);
    assert!(!store.read(&old.id()).unwrap().input.meaningful());
    drop(current);
    let mut resumed = app(&home, &directory, &fixture.endpoint);
    resumed.resume_session(&next);
    assert_eq!(resumed.persistence.as_ref().unwrap().id(), next);
    assert_eq!(resumed.state.editor.text, saved.text);
    assert_eq!(resumed.state.editor.cursor, saved.cursor);
    assert!(fixture.finish().is_empty());
}

#[test]
fn saved_prompts_cannot_replace_the_unsent_draft_before_or_after_resume() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    saved_exchange(&current);
    current.state.history.record("earlier prompt");
    current.state.editor.replace("unsent β draft".into());
    current.state.editor.cursor = 2;
    let draft = current.state.editor.clone();
    let check = |app: &mut App| {
        for (code, modifiers) in [(80, 4), (78, 4), (38, 0), (40, 0)] {
            app.input(Decoded::Key(terminal::Key {
                code,
                modifiers,
                character: 0,
            }))
            .unwrap();
            assert_eq!(app.state.editor, draft);
            assert!(app.state.queue.is_empty());
        }
        assert_eq!(app.state.history.snapshot(), ["earlier prompt"]);
    };
    check(&mut current);
    current.persist_input(true);
    let id = current.persistence.as_ref().unwrap().id();
    drop(current);
    let mut resumed = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    resumed.resume_session(&id);
    check(&mut resumed);
}

#[test]
fn a_failed_new_checkpoint_keeps_the_current_model_context_and_input() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut current = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    saved_exchange(&current);
    current.apply_selection("fixture/current".into(), Effort::High, false);
    current.state.editor.replace("keep this draft".into());
    current.persist_input(true);
    let id = current.persistence.as_ref().unwrap().id();
    let bucket = std::fs::read_dir(home.path().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let path = bucket.join(&id).join("session.jsonl");
    let original = std::fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&path, readonly).unwrap();
    assert!(!current.dispatch("/new".into()).unwrap());
    assert_eq!(current.persistence.as_ref().unwrap().id(), id);
    assert_eq!(current.archive.model, "fixture/current");
    assert_eq!(current.state.effort, "high");
    assert_eq!(current.state.editor.text, "keep this draft");
    assert!(matches!(
        current.state.notice.as_ref(),
        Some(notice) if matches!(notice.kind, Kind::Error)
    ));
    assert!(current.archive.events.lock().unwrap().iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("local_command")
            && event.get("command").and_then(Value::as_str) == Some("/new")
            && event.get("kind").and_then(Value::as_str) == Some("error")
    }));
    std::fs::set_permissions(&path, original).unwrap();
    current.persist_input(true);
    assert!(current.save_error.is_none());
}
