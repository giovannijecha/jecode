use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    events::Event,
    json::Value,
    test_support::{Directory, HttpFixture, Response, completion},
    tools::Tools,
};

fn app(home: &Directory, project: &Directory, endpoint: &str) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, tests::config(project), None)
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

fn live(app: &App) -> String {
    view::frame(&app.state, "fixture/model", "fixture")
        .live
        .iter()
        .map(line::Line::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_job(app: &mut App) {
    super::tests::wait_until(app, |app| app.job.is_none());
}

#[test]
fn clipped_rejected_key_diagnostic_still_offers_settings() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("x".repeat(9000)))]),
        )]),
    )]);
    let mut app = app(&home, &project, &fixture.endpoint);
    app.dispatch("Check the account".into()).unwrap();
    tests::finish(&mut app);
    let ending = app.state.ending.as_ref().unwrap();
    assert!(matches!(ending.kind, Kind::Error));
    assert_eq!(ending.action, Some(("/settings", "update key")));
    // The diagnostic stays as the turn's last transcript row.
    let Some(crate::tui::state::Item::Text {
        kind: Kind::Error,
        text,
    }) = app.state.items.last()
    else {
        panic!("the failed turn ends with its diagnostic");
    };
    assert!(text.contains("[provider diagnostic truncated]"));
    assert!(!text.contains("jecode setup"));
    fixture.finish();
}

#[test]
fn a_new_successful_turn_discards_stale_backend_failure_metadata() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Done.", vec![]))]);
    let mut app = app(&home, &project, &fixture.endpoint);
    app.state.event(Event::BackendFailure {
        reason: crate::backend::FailureReason::RejectedKey,
        diagnostic: "Previous failure".into(),
    });
    app.dispatch("Continue".into()).unwrap();
    assert!(app.state.backend_failure.is_none());
    tests::finish(&mut app);
    assert!(app.state.backend_failure.is_none());
    assert_ne!(
        app.state.notice.as_ref().and_then(|notice| notice.action),
        Some(("/settings", "update key"))
    );
    fixture.finish();
}

#[test]
fn automatic_queue_dispatch_and_catalog_loading_keep_an_unread_error() {
    for prompt in ["follow up", "/model", "/new"] {
        let home = Directory::new();
        let project = Directory::new();
        let (release, gate) = std::sync::mpsc::channel();
        let mut responses = vec![Response::GatedStream {
            head: "data: {\"choices\":[{\"delta\":{\"content\":\"First \"},\"finish_reason\":null}]}\n\n".into(),
            tail: "data: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
            release: gate,
        }];
        if prompt != "/new" {
            responses.push(Response::Json(
                200,
                if prompt == "/model" {
                    interaction_tests::catalog()
                } else {
                    completion("Second answer", vec![])
                },
            ));
        }
        let fixture = HttpFixture::streaming(responses);
        let mut app = app(&home, &project, &fixture.endpoint);
        app.dispatch("first request".into()).unwrap();
        app.state.queue.push(prompt).unwrap();
        app.state.notify(Feedback::result(
            Kind::Error,
            "Autosave failed after queuing",
        ));
        app.state
            .notify_copy(Feedback::result(Kind::Error, "Copy error after queuing"));
        release.send(()).unwrap();
        super::tests::wait_until(&mut app, |app| {
            app.worker.is_none() && app.job.is_none() && app.state.queue.messages().is_empty()
        });
        assert_eq!(
            app.state.notice.as_ref().unwrap().text,
            "Autosave failed after queuing",
            "{prompt}"
        );
        assert_eq!(
            app.state.copy_notice.as_ref().unwrap().text,
            "Copy error after queuing",
            "{prompt}"
        );
        if prompt == "/model" {
            assert!(matches!(
                app.state.selector.as_ref().unwrap().purpose,
                selector::Purpose::Models { .. }
            ));
        }
        assert_eq!(fixture.finish().len(), if prompt == "/new" { 1 } else { 2 });
    }
}

#[test]
fn autosave_recovery_clears_bookkeeping_but_keeps_the_error_until_the_next_send() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    app.archive.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Saved request")),
    ]));
    app.agent.as_ref().unwrap().save_session().unwrap();
    let bucket = std::fs::read_dir(home.path().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let journal = bucket
        .join(app.persistence.as_ref().unwrap().id())
        .join("session.jsonl");
    let original = std::fs::metadata(&journal).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&journal, readonly).unwrap();
    app.state.editor.replace("new draft".into());
    let failed = app.persist_input(true);
    std::fs::set_permissions(&journal, original).unwrap();
    assert!(failed);
    let message = app.state.notice.as_ref().unwrap().text.clone();
    assert!(message.contains("Autosave failed"));
    assert!(!app.persist_input(true));
    assert!(app.save_error.is_none());
    assert_eq!(app.state.notice.as_ref().unwrap().text, message);
    key(&mut app, 37, 0);
    assert_eq!(app.state.notice.as_ref().unwrap().text, message);
    app.state.sent();
    assert!(app.state.notice.is_none());
}

#[test]
fn worker_completion_and_connection_events_keep_a_pending_session_error_visible() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Completed answer", vec![]))]);
    let mut app = app(&home, &project, &fixture.endpoint);
    app.dispatch("Request".into()).unwrap();
    app.state
        .notify(Feedback::result(Kind::Error, "Pending session error"));
    app.state.event(Event::Recovering {
        attempt: 1,
        delay: Duration::from_secs(1),
        error: "Connection error".into(),
        reason: None,
    });
    app.state.event(Event::RecoveryFinished);
    app.state.event(Event::Maintenance {
        text: "Compacting context".into(),
    });
    app.state.event(Event::ContextCompacted {
        text: "Context compacted".into(),
    });
    super::tests::finish(&mut app);
    assert_eq!(
        app.state.notice.as_ref().unwrap().text,
        "Pending session error"
    );
    assert!(live(&app).contains("Pending session error"));
    assert!(
        app.state
            .rows()
            .iter()
            .flatten()
            .any(|line| line.plain() == "● Completed answer")
    );
    fixture.finish();
}

#[test]
fn api_key_removal_is_immediate_scoped_and_safe_under_repeat() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    app.config
        .settings
        .credentials
        .insert("anthropic-api".into(), "other-fixture-key".into());
    app.config.store.save(&app.config.settings).unwrap();
    app.open_access();
    key(&mut app, 40, 0); // No saved OpenAI API key.
    assert!(!live(&app).contains("Ctrl+D"));
    key(&mut app, 68, 4);
    assert!(app.config.settings.credential_for("openrouter").is_some());
    app.input(Decoded::Text("anthropic api".into())).unwrap();
    assert!(live(&app).contains("Ctrl+D remove"));
    key(&mut app, 68, 4);
    assert!(
        app.config
            .settings
            .credential_for("anthropic-api")
            .is_none()
    );
    let menu = app.state.selector.as_ref().unwrap();
    assert_eq!(
        menu.chosen(),
        Some(selector::Choice::ApiKey("anthropic-api"))
    );
    assert!(menu.configured_key().is_none());
    assert!(!live(&app).contains("other-fixture-key"));
    // Even if focus returns to the first saved key, a held shortcut is inert.
    app.open_access();
    key(&mut app, 68, 4);
    let saved = app.config.store.load().unwrap().unwrap();
    assert!(saved.credential_for("anthropic-api").is_none());
    assert!(saved.credential_for("openrouter").is_some());
    key(&mut app, 40, 0);
    key(&mut app, 38, 0);
    key(&mut app, 68, 4);
    assert!(app.config.settings.credential_for("openrouter").is_none());
    let saved = std::fs::read_to_string(app.config.store.path()).unwrap();
    assert!(!saved.contains("isolated-fixture-key") && saved.contains("fixture/model"));
    assert_eq!(app.archive.model, "fixture/model");
    assert!(!live(&app).contains("OpenRouter API key removed"));
}

#[test]
fn closing_selectors_and_settings_is_silent_and_retains_the_draft() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    app.state.editor.replace("kept\ndraft".into());
    app.state.editor.cursor = 2;
    for _ in 0..3 {
        app.local_start("/model");
        app.state.selector = Some(selector::Selector::loading(
            "Model",
            "Loading model catalog…",
            false,
        ));
        key(&mut app, 27, 0);
        assert!(app.state.selector.is_none());
        assert!(app.state.notice.is_none());
        assert!(!live(&app).contains("Selection cancelled"));
    }
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("5".into())).unwrap();
    key(&mut app, 13, 0);
    key(&mut app, 27, 0);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Access
    ));
    assert!(app.state.notice.is_none());
    key(&mut app, 27, 0);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        selector::Purpose::Settings
    ));
    key(&mut app, 27, 0);
    assert!(app.state.selector.is_none());
    assert!(app.state.notice.is_none());
    assert_eq!(app.state.editor.text, "kept\ndraft");
    assert_eq!(app.state.editor.cursor, 2);
    assert!(app.state.rows().iter().all(Vec::is_empty));
    assert!(
        app.agent
            .as_ref()
            .unwrap()
            .sessions()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .is_empty()
    );
}

#[test]
fn keyboard_help_closes_without_sending_or_losing_a_preserved_draft() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    app.state.editor.replace("first\nsecond".into());
    app.state.editor.cursor = 2;
    {
        app.help();
        assert!(app.state.information.is_some());
        assert!(
            view::frame(&app.state, "fixture", "fixture")
                .cursor
                .is_none()
        );
        assert!(app.state.rows().iter().all(Vec::is_empty));
        assert!(
            !app.state
                .expire_feedback(Instant::now() + Duration::from_secs(60))
        );
        assert!(app.state.information.is_some());
        key(&mut app, 13, 0);
        assert!(app.state.information.is_none());
        assert!(app.worker.is_none());
        assert_eq!(app.state.editor.text, "first\nsecond");
        assert_eq!(app.state.editor.cursor, 2);
        app.help();
        key(&mut app, 67, 4);
        assert!(app.state.information.is_none());
        assert_eq!(app.state.editor.text, "first\nsecond");
    }
    // The sheet holds the keys: nothing reaches the draft it hides.
    app.help();
    app.input(Decoded::Text("α🙂\n".into())).unwrap();
    app.input(Decoded::Paste("pasted".into())).unwrap();
    key(&mut app, 8, 0);
    key(&mut app, 71, 4);
    assert!(app.state.information.is_some());
    assert!(app.state.selector.is_none());
    assert_eq!(app.state.editor.text, "first\nsecond");
    assert_eq!(app.state.editor.cursor, 2);
    assert!(app.worker.is_none());
}

#[test]
fn ignored_input_in_a_loading_selector_keeps_the_warning() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    app.state.selector = Some(selector::Selector::loading("Models", "Loading", false));
    app.warn("Insertion rejected");
    app.input(Decoded::Text("ignored".into())).unwrap();
    key(&mut app, 13, 0);
    assert_eq!(
        app.state.notice.as_ref().unwrap().text,
        "Insertion rejected"
    );
}

#[test]
fn expired_feedback_is_redrawn_while_idle_and_typing_dismisses_both_result_slots() {
    let home = Directory::new();
    let project = Directory::new();
    let mut app = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    let before = Instant::now() - Duration::from_secs(5);
    app.state.notice = Some(Feedback::at(Kind::Notice, "Previous session", before));
    assert!(app.poll().unwrap());
    assert!(app.state.notice.is_none());
    app.state.notice = Some(Feedback::result(Kind::Notice, "Defaults saved"));
    app.state.copy_notice = Some(Feedback::result(Kind::Warning, "Copy sent to terminal"));
    app.state.editor.replace("raft".into());
    key(&mut app, 36, 0);
    assert_eq!(app.state.editor.cursor, 0);
    assert!(app.state.notice.is_some());
    assert!(app.state.copy_notice.is_some());
    app.input(Decoded::Text("d".into())).unwrap();
    assert!(app.state.notice.is_none());
    assert!(app.state.copy_notice.is_none());
    app.dispatch("/unknown".into()).unwrap();
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("Unknown command")
    );
    assert!(
        !app.state
            .expire_feedback(Instant::now() + Duration::from_secs(60))
    );
    // Errors outlast keys and wait for the next send.
    key(&mut app, 37, 0);
    assert!(
        app.state
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("Unknown command")
    );
    app.state.sent();
    assert!(app.state.notice.is_none());
    assert_eq!(app.state.editor.text, "draft");
}

#[test]
fn catalog_and_key_validation_use_one_correct_loading_title() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(200, interaction_tests::catalog())]);
    let mut app = app(&home, &project, &fixture.endpoint);
    app.dispatch("/model".into()).unwrap();
    assert_eq!(live(&app).matches("Loading model catalog…").count(), 1);
    assert!(app.state.notice.is_none());
    wait_job(&mut app);
    assert!(!live(&app).contains("Loading model catalog…"));
    key(&mut app, 27, 0);
    assert!(app.state.notice.is_none());
    fixture.finish();

    let fixture = HttpFixture::new(vec![(200, Value::object([("data", Value::Null)]))]);
    app.agent
        .as_mut()
        .unwrap()
        .replace_client(OpenRouter::fixture(fixture.endpoint.clone()));
    app.dispatch("/settings".into()).unwrap();
    app.input(Decoded::Text("5".into())).unwrap();
    key(&mut app, 13, 0);
    app.input(Decoded::Text("isolated-key".into())).unwrap();
    key(&mut app, 13, 0);
    assert_eq!(live(&app).matches("Checking API key…").count(), 1);
    assert!(!live(&app).contains("Loading model catalog"));
    assert!(app.state.notice.is_none());
    wait_job(&mut app);
    fixture.finish();
}

#[test]
fn resume_keeps_conversation_and_audit_records_without_reviving_old_ui_messages() {
    let home = Directory::new();
    let project = Directory::new();
    let mut first = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    for (role, text) in [("user", "Saved question"), ("assistant", "Saved answer")] {
        first.archive.messages.lock().unwrap().push(Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(text)),
        ]));
    }
    first.archive.events.lock().unwrap().push(Value::object([
        ("type", Value::string("turn_error")),
        ("after_message", Value::number(3)),
        ("partial_text", Value::string("Recovered partial")),
        ("error", Value::string("Old connection error")),
        ("kind", Value::string("error")),
    ]));
    first.dispatch("/help".into()).unwrap();
    first.local_start("/model");
    first.local_finish_quiet(
        Kind::Warning,
        "Selection cancelled · previous settings kept",
    );
    let id = first.persistence.as_ref().unwrap().id();
    drop(first);
    let mut resumed = app(&home, &project, "http://127.0.0.1:1/chat/completions");
    resumed.resume_session(&id);
    let rows = resumed
        .state
        .rows()
        .iter()
        .flatten()
        .map(line::Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rows.contains("Saved answer"));
    assert!(rows.contains("Recovered partial"));
    for old in [
        "Old connection error",
        "Partial response",
        "Selection cancelled",
        "Commands and controls",
    ] {
        assert!(!rows.contains(old));
        assert!(!live(&resumed).contains(old));
    }
    assert!(resumed.state.information.is_none());
    let saved = resumed.persistence.as_ref().unwrap().snapshot();
    assert!(saved.events.iter().any(|event| event.get("error").and_then(Value::as_str) == Some("Old connection error")));
    assert!(
        saved
            .events
            .iter()
            .any(|event| event.get("command").and_then(Value::as_str) == Some("/help"))
    );
}

#[test]
fn a_billed_failure_shows_the_serving_provider_and_cost() {
    let home = Directory::new();
    let project = Directory::new();
    let reply = crate::json::parse(r#"{"provider":"One","usage":{"cost":0.004},"choices":[{"message":{"role":"assistant","content":"Partial"},"finish_reason":"length"}]}"#).unwrap();
    let fixture = HttpFixture::new(vec![(200, reply)]);
    let mut app = app(&home, &project, &fixture.endpoint);
    app.state.width = 120;
    app.dispatch("Check the report".into()).unwrap();
    tests::finish(&mut app);
    assert!(
        !app.state
            .items
            .iter()
            .any(|item| matches!(item, state::Item::TurnSummary { .. }))
    );
    let row = live(&app);
    assert!(
        row.contains("Failed") && row.contains("Served by One · $0.004 charged"),
        "{row}"
    );
    assert_eq!(fixture.finish().len(), 1);
}
