//! The real terminal loop must advance work after the last input event.
use super::*;
use crate::{attachments::Prompt, test_support::Response};
use std::{fs, path::Path, sync::mpsc};

fn run(scenario: &str) {
    let directory = Directory::new();
    let executable = std::env::current_exe().unwrap();
    let result = native_script::pty(
        native_pty_source(),
        "Run",
        &[
            &executable.to_string_lossy(),
            &directory.path().to_string_lossy(),
            scenario,
        ],
        &directory,
        Duration::from_secs(60),
        false,
    );
    assert_eq!(
        result.exit_code,
        Some(0),
        "{}\n{}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(!result.timed_out);
}

#[test]
#[ignore = "requires Windows ConPTY to verify a save before further input or exit"]
fn native_windows_idle_autosave() {
    run("idle-autosave");
}

#[test]
#[ignore = "requires Windows ConPTY to verify a collaborator return wakes a quiet loop"]
fn native_windows_idle_collaboration() {
    run("idle-collaboration");
}

#[test]
#[ignore = "requires Windows ConPTY to close a panel without any follow-up key"]
fn native_windows_idle_dispatch() {
    run("idle-dispatch");
}

fn config(path: &Path) -> SessionConfig {
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    SessionConfig {
        store: Store::new(path.join("home")),
        settings,
    }
}

pub(super) fn autosave(path: &Path) {
    let config = config(path);
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(path).unwrap(),
    );
    agent
        .enable_sessions(config.store.path().parent().unwrap())
        .unwrap();
    let handle = agent.sessions().unwrap();
    let (store, id) = (handle.store(), handle.id());
    drop(handle);
    // Only a conversation with history (or attachments) owns a journal.
    let messages = agent.archive().messages;
    messages.lock().unwrap().extend([
        crate::json::Value::object([
            ("role", crate::json::Value::string("user")),
            (
                "content",
                crate::json::Value::string("Earlier fixture request"),
            ),
        ]),
        crate::json::Value::object([
            ("role", crate::json::Value::string("assistant")),
            (
                "content",
                crate::json::Value::string("Earlier fixture answer"),
            ),
        ]),
    ]);
    agent.save_session().unwrap();
    let saved = path.join("draft-saved");
    let check = thread::spawn(move || {
        wait_for("draft journaled while idle", || {
            store
                .fixture_load(&id)
                .is_ok_and(|document| document.input.draft.text == "durable idle draft")
        });
        // The driver waits for disk evidence before sending the exit key.
        fs::write(saved, "saved").unwrap();
    });
    launch(agent, config, "");
    check.join().unwrap();
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let stop = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < stop, "Waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn gated(text: &str, release: mpsc::Receiver<()>) -> Response {
    Response::GatedStream {
        head: format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\n"
        ),
        tail: "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
            .into(),
        release,
    }
}

fn launch(agent: Agent, config: SessionConfig, draft: &str) {
    crate::tui::launch(
        agent,
        config,
        None,
        Prompt::plain(draft),
        None,
        Default::default(),
    )
    .unwrap();
}

pub(super) fn collaboration(path: &Path) {
    let config = config(path);
    let main = HttpFixture::new(vec![
        (200, completion("Reviewed the idle return.", vec![])),
        (200, completion("Reviewed after panel close.", vec![])),
    ]);
    let (release_idle, idle) = mpsc::channel();
    let (release_panel, panel) = mpsc::channel();
    let child = HttpFixture::streaming(vec![
        gated("First report.", idle),
        gated("Second report.", panel),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(main.endpoint.clone()),
        Tools::new(path).unwrap(),
    );
    agent
        .enable_sessions(config.store.path().parent().unwrap())
        .unwrap();
    let observer = agent.collaboration();
    for title in ["Idle collaborator", "Panel collaborator"] {
        observer
            .create(
                path,
                crate::collaboration::Spec {
                    title: title.into(),
                    instructions: "Make a local fixture report".into(),
                    context: String::new(),
                },
                |root| {
                    Ok(Agent::new(
                        OpenRouter::fixture(child.endpoint.clone()),
                        Tools::new(root)?,
                    ))
                },
            )
            .unwrap();
    }
    observer.release_created(&["a1".into()]);
    let path = path.to_path_buf();
    let gates = thread::spawn(move || {
        wait_for("idle return signal", || path.join("release-idle").is_file());
        release_idle.send(()).unwrap();
        wait_for("panel return signal", || {
            path.join("release-panel").is_file()
        });
        observer.release_created(&["a2".into()]);
        release_panel.send(()).unwrap();
        wait_for("committed panel return", || {
            observer.events_since(0).1.iter().any(|event| {
                event.get("kind").and_then(crate::json::Value::as_str) == Some("returned")
                    && event.get("id").and_then(crate::json::Value::as_str) == Some("a2")
            })
        });
        fs::write(path.join("panel-returned"), "returned").unwrap();
    });
    launch(agent, config, "held composer draft");
    gates.join().unwrap();
    let requests = main.finish();
    for (request, report) in requests.iter().zip(["First report.", "Second report."]) {
        assert!(request.body.encode().contains(report));
    }
    child.finish();
}

pub(super) fn dispatch(path: &Path) {
    let config = config(path);
    let (release, gate) = mpsc::channel();
    let fixture = HttpFixture::streaming(vec![gated("Native queued turn.", gate)]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(path).unwrap(),
    );
    agent
        .enable_sessions(config.store.path().parent().unwrap())
        .unwrap();
    let handle = agent.sessions().unwrap();
    let (store, id) = (handle.store(), handle.id());
    drop(handle);
    let path = path.to_path_buf();
    let task = thread::spawn(move || {
        wait_for("queued turn release", || {
            path.join("release-turn").is_file()
        });
        release.send(()).unwrap();
        wait_for("queued turn finished under panel", || {
            store.fixture_load(&id).is_ok_and(|document| {
                !document.pending.active && document.input.queued == ["/export"]
            })
        });
        fs::write(path.join("turn-ready"), "ready").unwrap();
    });
    launch(agent, config, "");
    task.join().unwrap();
    assert_eq!(fixture.finish().len(), 1);
}
