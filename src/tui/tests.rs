use super::*;
use crate::backend::openrouter::OpenRouter;
use crate::config::{Settings, Store};
use crate::json::{self, Value};
use crate::test_support::{Directory, HttpFixture, completion, tool_call};
use crate::tools::Tools;
use std::fs;
use std::thread;
use std::time::Instant;

mod flow_tests;
mod native_smoke;
mod project_instruction_tests;
mod quit_tests;

// The assistant's arguments also contain the fixture output. Only a matching
// tool response proves that the command actually produced it.
pub(super) fn exported_execution(export: &Value, id: &str, exit: i32) -> Value {
    let message = export
        .get("messages")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .find(|message| {
            message.get("role").and_then(Value::as_str) == Some("tool")
                && message.get("tool_call_id").and_then(Value::as_str) == Some(id)
        })
        .unwrap_or_else(|| panic!("missing execution result for {id}"));
    let result = json::parse(message.get("content").and_then(Value::as_str).unwrap()).unwrap();
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some("completed")
    );
    assert_eq!(result.get("root_exit_code"), Some(&Value::number(exit)));
    result
}

pub(super) fn config(directory: &Directory) -> SessionConfig {
    SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    }
}
/// Keep the fixture settings in sync with Agent::new when starting another session.
pub(super) fn full_app(mut app: App) -> App {
    app.config.settings.default_mode = crate::mode::Mode::Full;
    app
}
fn app(directory: &Directory, fixture: &HttpFixture) -> App {
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    full_app(App::new(agent, config(directory), None))
}
pub(super) fn submit(app: &mut App, text: &str) {
    app.state.editor.insert(text);
    app.edited();
    assert!(!app.submit().unwrap());
}
pub(super) fn finish(app: &mut App) {
    wait_until(app, |app| app.worker.is_none());
}
/// Waits for fixture state; latency assertions belong at the operation boundary.
pub(super) fn wait_until(app: &mut App, ready: impl Fn(&App) -> bool) {
    let started = Instant::now();
    while !ready(app) {
        app.poll().unwrap();
        if ready(app) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "TUI fixture did not reach the expected state; worker: {}, job: {}, notice: {:?}",
            app.worker.is_some(),
            app.job.is_some(),
            app.state.notice.as_ref().map(|notice| &notice.text)
        );
        thread::sleep(Duration::from_millis(5));
    }
}
/// Conversation messages in transcript order, as `role: text`.
pub(super) fn rows(app: &App) -> Vec<String> {
    app.state
        .items
        .iter()
        .filter_map(|item| match item {
            state::Item::Text {
                kind: Kind::User,
                text,
            } => Some(format!("user: {text}")),
            state::Item::Text {
                kind: Kind::Assistant,
                text,
            } => Some(format!("assistant: {text}")),
            _ => None,
        })
        .collect()
}
/// The last durable user task; runtime state messages are excluded.
pub(super) fn task_content(request: &crate::test_support::Request) -> String {
    let messages = request.body.get("messages").unwrap().as_array().unwrap();
    messages
        .iter()
        .rev()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .find(|message| {
            !message
                .get("content")
                .and_then(Value::as_str)
                .is_some_and(|content| content.starts_with("Jecode session state"))
        })
        .unwrap()
        .get("content")
        .and_then(Value::as_str)
        .unwrap()
        .into()
}

/// The latest runtime state in the request, wherever it was first sent.
pub(super) fn runtime_state(request: &crate::test_support::Request) -> String {
    let messages = request.body.get("messages").unwrap().as_array().unwrap();
    messages
        .iter()
        .rev()
        .filter_map(|message| message.get("content").and_then(Value::as_str))
        .find(|content| content.starts_with("Jecode session state"))
        .unwrap()
        .into()
}

#[test]
fn worker_results_previews_export_and_local_commands_use_the_same_conversation() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Inspecting.",
                vec![
                    tool_call(
                        "write-1",
                        "write",
                        Value::object([
                            ("path", Value::string("fixture.txt")),
                            ("content", Value::string("before\nisolated-fixture-key")),
                        ]),
                    ),
                    tool_call(
                        "read-1",
                        "read",
                        Value::object([("path", Value::string("fixture.txt"))]),
                    ),
                    tool_call(
                        "edit-1",
                        "edit",
                        Value::object([
                            ("path", Value::string("fixture.txt")),
                            (
                                "edits",
                                Value::Array(vec![Value::object([
                                    ("old_text", Value::string("before")),
                                    ("new_text", Value::string("after")),
                                ])]),
                            ),
                        ]),
                    ),
                    tool_call(
                        "exec-1",
                        "execute",
                        crate::test_support::execute_args(&[
                            "cat:fixture.txt",
                            "err:problem",
                            "exit:7",
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion("Finished, with exit 7.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Inspect the fixture.");
    app.input(Decoded::Key(terminal::Key {
        code: 79,
        modifiers: 4,
        character: 15,
    }))
    .unwrap();
    submit(&mut app, "/export"); // A snapshot can also be exported while a turn is running.
    finish(&mut app);
    assert_eq!(app.state.status, "Ready");
    assert!(
        app.state
            .rows()
            .iter()
            .flatten()
            .any(|row| row.plain() == "● Finished, with exit 7.")
    );
    let rows = app.state.rows();
    let trace = rows
        .iter()
        .flatten()
        .find(|row| row.plain().contains("─ tool use"))
        .unwrap()
        .plain();
    assert!(
        !trace.contains("fixture.txt") && !trace.contains("exit 7"),
        "{trace}"
    );
    assert!(app.state.items.iter().any(|item| matches!(item, state::Item::Tool { result: Some(result), .. } if result.encode().contains("[redacted]"))));
    assert!(
        !rows
            .iter()
            .flatten()
            .any(|row| row.plain().contains("isolated-fixture-key"))
    );
    let path = app.archive.save().unwrap();
    let text = fs::read_to_string(path).unwrap();
    let document = json::parse(&text).unwrap();
    let messages = document.get("messages").unwrap().as_array().unwrap();
    assert_eq!(messages.len(), 8);
    assert!(text.contains("fixture-reasoning"));
    assert!(!text.contains("isolated-fixture-key"));
    assert_eq!(fixture.finish().len(), 2);
    submit(&mut app, "/clear");
    assert_eq!(
        app.archive
            .document()
            .get("messages")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn one_tool_per_model_request_keeps_each_read_and_the_next_turn_preserves_it() {
    let directory = Directory::new();
    fs::write(
        directory.path().join("fixture.txt"),
        "first\nsecond\nthird\n",
    )
    .unwrap();
    let mut responses = (1..=3)
        .map(|offset| {
            (
                200,
                completion(
                    "",
                    vec![tool_call(
                        &format!("read-{offset}"),
                        "read",
                        Value::object([
                            ("path", Value::string("fixture.txt")),
                            ("offset", Value::number(offset)),
                            ("limit", Value::number(1)),
                        ]),
                    )],
                ),
            )
        })
        .collect::<Vec<_>>();
    responses.push((200, completion("Finished.", vec![])));
    responses.push((200, completion("Next request completed.", vec![])));
    let fixture = HttpFixture::new(responses);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Inspect three file lines.");
    finish(&mut app);
    assert_eq!(app.state.status, "Ready");
    let settled = app.state.rows();
    let trace = settled
        .iter()
        .flatten()
        .map(line::Line::plain)
        .filter(|row| row.contains("─ tool use"))
        .collect::<Vec<_>>();
    assert_eq!(trace.len(), 1);
    assert!(trace[0].contains("─ tool use · 3 ─"), "{}", trace[0]);
    assert_eq!(
        app.state
            .items
            .iter()
            .filter(|item| matches!(
                item,
                state::Item::Tool {
                    result: Some(_),
                    ..
                }
            ))
            .count(),
        3
    );
    for (index, word) in ["first", "second", "third"].into_iter().enumerate() {
        let file_line = format!("{}: {word}", index + 1);
        assert!(
            !settled
                .iter()
                .flatten()
                .any(|row| row.plain().contains(&file_line))
        );
    }
    assert_eq!(
        view::frame(&app.state, "fixture", "folder").history.len(),
        settled.len()
    );
    submit(&mut app, "Another request.");
    finish(&mut app);
    assert_eq!(app.state.rows()[..settled.len()], settled);
    assert_eq!(fixture.finish().len(), 5);
}

#[test]
fn cancellation_keeps_matching_results_stops_pending_writes_and_allows_another_turn() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call(
                        "slow",
                        "execute",
                        crate::test_support::execute_args(&[
                            "out:started",
                            "write:marker:ready",
                            "sleep:20000",
                        ]),
                    ),
                    tool_call(
                        "pending",
                        "write",
                        Value::object([
                            ("path", Value::string("must-not-exist")),
                            ("content", Value::string("pending")),
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion("Recovered.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Run the fixture.");
    let started = Instant::now();
    while !directory.path().join("marker").exists() {
        app.poll().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    submit(&mut app, "/export");
    app.worker.as_ref().unwrap().cancel();
    finish(&mut app);
    assert!(!directory.path().join("must-not-exist").exists());
    let document = app.archive.document();
    let messages = document.get("messages").unwrap().as_array().unwrap();
    assert_eq!(
        messages[3].get("tool_call_id").and_then(Value::as_str),
        Some("slow")
    );
    assert!(
        messages[3]
            .get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("started")
    );
    assert_eq!(
        messages[4].get("tool_call_id").and_then(Value::as_str),
        Some("pending")
    );
    // The stopped turn returns the waiting command to the empty composer.
    assert_eq!(app.state.editor.text, "/export");
    assert!(app.state.queue.is_empty());
    app.state.editor.take();
    submit(&mut app, "Continue.");
    finish(&mut app);
    assert!(
        app.state
            .rows()
            .iter()
            .flatten()
            .any(|row| row.plain() == "● Recovered.")
    );
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn unused_shortcut_and_native_scroll_keys_preserve_the_draft_and_conversation() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.state.editor.insert("first\nsecond");
    let cursor = app.state.editor.cursor;
    app.state
        .message(Kind::Assistant, &"previous response\n".repeat(40));
    let before = app.state.rows();
    for (code, modifiers, character) in [
        (79, 4, 15),
        (33, 0, 0),
        (34, 0, 0),
        (33, 6, 0),
        (34, 6, 0),
        (38, 6, 0),
        (40, 6, 0),
        (36, 6, 0),
        (35, 6, 0),
        (9, 0, 0),
        (113, 0, 0),
    ] {
        app.input(Decoded::Key(terminal::Key {
            code,
            modifiers,
            character,
        }))
        .unwrap();
        assert_eq!(app.state.editor.text, "first\nsecond");
        assert_eq!(app.state.editor.cursor, cursor);
        assert_eq!(app.state.rows(), before);
    }
    app.input(Decoded::Key(terminal::Key {
        code: 38,
        modifiers: 0,
        character: 0,
    }))
    .unwrap();
    assert_eq!(app.state.editor.cursor, "first".len());
    assert_eq!(
        app.archive
            .document()
            .get("messages")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(fixture.finish().is_empty());
}
