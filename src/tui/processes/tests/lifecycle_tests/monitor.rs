use super::*;
use std::sync::{Arc, mpsc};

fn monitor(command: &str) -> Value {
    tool_call(
        "watch",
        "bash",
        Value::object([
            ("command", Value::string(command)),
            ("wait_ms", Value::number(0)),
            ("notify_prefix", Value::string("WATCH_CHANGES")),
        ]),
    )
}

fn updates(app: &App) -> Vec<&Value> {
    app.state
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Tool {
                id,
                result: Some(value),
                ..
            } if id.starts_with("process-update:") => Some(value),
            _ => None,
        })
        .collect()
}

#[test]
fn one_live_monitor_wakes_the_ui_twice_without_a_model_turn() {
    let home = Directory::new();
    let directory = Directory::new();
    let command = "until [ -e first ]; do sleep 0.02; done; echo noise; echo WATCH_CHANGES error >&2; echo WATCH_CHANGES Added; until [ -e next ]; do sleep 0.02; done; printf 'WATCH_CHANGES Edited\\nWATCH_CHANGES Moved\\n'; until [ -e finish ]; do sleep 0.02; done; exit 7";
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![monitor(command)])),
        (200, completion("Watching.", vec![])),
        (200, completion("Exited.", vec![])),
    ]);
    let mut app = session_app(&home, &directory, &fixture);
    submit(&mut app, "Watch the board.");
    wait_until(&mut app, |app| app.worker.is_none());
    let observer = app.process_observer.clone();
    let id = observer.processes().unwrap()[0].id.clone();
    let messages = app.archive.messages.lock().unwrap().len();
    app.state.editor.insert("draft");
    let (wake, wakes) = mpsc::channel();
    observer.on_change(Arc::new(move || {
        let _ = wake.send(());
    }));
    for (index, gate, summary) in [
        (0, "first", "1 update · Added"),
        (1, "next", "2 updates · Moved"),
    ] {
        create(&directory, gate);
        // No process poll, user input or periodic redraw. Only wake and timer.
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        app.poll().unwrap();
        if let Some(deadline) = app.process_update_due {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            app.poll().unwrap();
        }
        assert_eq!(updates(&app).len(), index + 1);
        assert_eq!(
            updates(&app)[index]
                .get("process_id")
                .and_then(Value::as_str),
            Some(id.as_str())
        );
        assert!(rows(&app).contains(summary), "{}", rows(&app));
        assert_eq!(app.state.editor.prompt().text, "draft");
        assert_eq!(app.archive.messages.lock().unwrap().len(), messages);
        assert!(app.worker.is_none());
        assert!(!app.agent.as_ref().unwrap().can_continue_processes());
        assert_eq!(completion_rows(&app), 0);
        assert_eq!(saved_completions(&app), 0);
        assert!(footer(&app).contains("1 running"));
        assert!(wakes.try_recv().is_err());
    }
    key(&mut app, 79, 4); // Ctrl+O opens the batch, not the process log.
    assert!(
        rows(&app)
            .lines()
            .any(|row| row.trim_end().ends_with("Edited")),
        "{}",
        rows(&app)
    );
    key(&mut app, 79, 4);
    create(&directory, "finish");
    wait_until(&mut app, |app| {
        app.worker.is_none() && rows(app).contains("Exited.")
    });
    assert_eq!(completion_rows(&app), 1);
    assert_eq!(saved_completions(&app), 1);
    let session = app.persistence.as_ref().unwrap().id();
    drop(app);

    let mut resumed = session_app(&home, &directory, &fixture);
    resumed.resume_session(&session);
    assert_eq!(updates(&resumed).len(), 2);
    assert_eq!(completion_rows(&resumed), 1);
    assert!(!resumed.agent.as_ref().unwrap().can_continue_processes());
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(delivered(&requests[2].body));
}
