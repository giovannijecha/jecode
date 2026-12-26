use super::*;
use std::sync::{Arc, mpsc};

fn monitor(command: &str) -> Value {
    tool_call(
        "watch",
        "bash",
        Value::object([
            ("command", Value::string(command)),
            ("wait_ms", Value::number(0)),
            (
                "notify",
                Value::object([("prefix", Value::string("WATCH_CHANGES"))]),
            ),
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
    for (index, gate, summary) in [(0, "first", "1 update"), (1, "next", "3 updates")] {
        create(&directory, gate);
        // No process poll, user input or periodic redraw. Only wake and timer.
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        app.poll().unwrap();
        if let Some(deadline) = app.process_update_due {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            app.poll().unwrap();
        }
        assert_eq!(updates(&app).len(), 1);
        assert_eq!(!app.pending_alerts.is_empty(), index == 1);
        assert_eq!(
            updates(&app)[0].get("process_id").and_then(Value::as_str),
            Some(id.as_str())
        );
        assert!(rows(&app).contains(summary), "{}", rows(&app));
        assert_eq!(app.state.editor.prompt().text, "draft");
        assert_eq!(app.archive.messages.lock().unwrap().len(), messages);
        assert!(app.worker.is_none());
        assert!(!app.agent.as_ref().unwrap().can_continue_processes());
        assert_eq!(completion_rows(&app), 0);
        assert_eq!(saved_completions(&app), 0);
        assert!(!footer(&app).contains("1 running"));
        assert!(wakes.try_recv().is_err());
    }
    assert_eq!(
        updates(&app)[0].get("stdout").and_then(Value::as_str),
        Some("Added\nEdited\nMoved")
    );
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
    assert_eq!(updates(&resumed).len(), 1);
    let update = updates(&resumed)[0];
    assert_eq!(update.get("count").and_then(Value::as_usize), Some(3));
    assert_eq!(
        update.get("stdout").and_then(Value::as_str),
        Some("Added\nEdited\nMoved")
    );
    assert_eq!(completion_rows(&resumed), 1);
    assert!(!resumed.agent.as_ref().unwrap().can_continue_processes());
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(delivered(&requests[2].body));
}

fn pending() -> crate::tui::PendingAlert {
    crate::tui::PendingAlert {
        due: Instant::now(),
        retrying: false,
        at: 0,
        in_turn: false,
        event: Value::object([
            ("type", Value::string("process_update")),
            ("process_id", Value::string("process-1")),
            ("update_id", Value::string("update-1")),
            ("command", Value::string("build")),
            ("count", Value::number(4)),
            ("stdout", Value::string("original session only")),
        ]),
    }
}

#[test]
fn pending_alert_cannot_cross_an_async_session_deletion() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut app = crate::tui::delete_tests::app(&home, &directory);
    crate::tui::delete_tests::seed(&mut app, "Delete this conversation");
    let id = app.persistence.as_ref().unwrap().id();
    crate::tui::delete_tests::confirm(&mut app, &id);
    app.pending_alerts.push_back(pending()); // batch while the deletion worker runs
    app.finish_delete(true).unwrap();
    assert_ne!(app.persistence.as_ref().unwrap().id(), id);
    app.poll_processes();
    assert!(app.pending_alerts.is_empty());
    assert!(
        app.archive
            .events
            .lock()
            .unwrap()
            .iter()
            .all(|e| e.get("update_id").is_none())
    );
}

fn batch(id: &str) -> Value {
    Value::object([
        ("type", Value::string("process_update")),
        ("process_id", Value::string(id)),
        ("update_id", Value::string(crate::sessions::identifier())),
        ("command", Value::string("build")),
        ("count", Value::number(1)),
        ("stdout", Value::string(id)),
    ])
}

#[test]
fn a_local_command_separates_alerts_from_the_same_process() {
    use crate::sessions::Record;

    let home = Directory::new();
    let directory = Directory::new();
    let mut app = crate::tui::delete_tests::app(&home, &directory);
    crate::tui::delete_tests::seed(&mut app, "Watch the build");
    let first = batch("build");
    let next = batch("build");
    app.record_process_event(first.clone());
    app.record_process_event(batch("build"));
    assert_eq!(updates(&app).len(), 1);
    submit(&mut app, "/export");
    app.poll_processes();
    assert!(app.pending_alerts.is_empty());
    app.record_process_event(next.clone());
    assert_eq!(updates(&app).len(), 2);
    assert!(app.pending_alerts.is_empty());

    let handle = app.persistence.as_ref().unwrap();
    let saved = handle.store().read(&handle.id()).unwrap();
    let records = saved.records();
    let [
        ..,
        Record::ProcessUpdate { event: before },
        Record::Local { command, .. },
        Record::ProcessUpdate { event: after },
    ] = records.as_slice()
    else {
        panic!("expected separate alerts around the local command");
    };
    assert_eq!(command, "/export");
    assert_eq!(before.get("update_id"), first.get("update_id"));
    assert_eq!(before.get("count"), Some(&Value::number(2)));
    assert_eq!(after.get("update_id"), next.get("update_id"));
    assert_eq!(after.get("count"), Some(&Value::number(1)));
}

#[test]
fn journal_failure_preserves_first_and_revised_alerts_across_groups() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut app = crate::tui::delete_tests::app(&home, &directory);
    crate::tui::delete_tests::seed(&mut app, "Recover alerts");
    let handle = app.persistence.as_ref().unwrap().clone();
    let journal = handle.store().fixture_journal(&handle.id());
    let parked = journal.with_extension("parked");
    app.record_process_event(batch("first"));
    app.record_process_event(batch("first"));
    std::fs::rename(&journal, &parked).unwrap();
    std::fs::create_dir(&journal).unwrap();
    app.record_process_event(batch("second"));
    let deletion = app.start_delete(&handle.id());
    assert!(app.deletion_job.is_none());
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&parked, &journal).unwrap();
    app.record_process_event(batch("third"));
    app.record_process_event(batch("third"));
    app.flush_alerts().unwrap();
    let saved: Vec<_> = handle
        .snapshot()
        .records()
        .into_iter()
        .filter_map(|record| {
            let crate::sessions::Record::ProcessUpdate { event } = record else {
                return None;
            };
            Some((text_of(&event, "stdout"), event.get("count")?.as_usize()?))
        })
        .collect();
    assert_eq!(
        saved,
        [
            ("first".into(), 2),
            ("second".into(), 1),
            ("third".into(), 2)
        ]
    );
    deletion.unwrap();
}

#[test]
fn a_failed_alert_checkpoint_remains_available_for_retry() {
    let home = Directory::new();
    let directory = Directory::new();
    let mut app = crate::tui::delete_tests::app(&home, &directory);
    crate::tui::delete_tests::seed(&mut app, "Retry this snapshot");
    let handle = app.persistence.as_ref().unwrap().clone();
    let journal = handle.store().fixture_journal(&handle.id());
    let parked = journal.with_extension("parked");
    std::fs::rename(&journal, &parked).unwrap();
    std::fs::create_dir(&journal).unwrap();
    app.record_process_event(batch("first"));
    let result = app.flush_alerts();
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&parked, &journal).unwrap();
    assert!(result.is_err());
    let retry = app.pending_alerts.front().unwrap().due;
    assert!(retry > Instant::now());
    app.poll_processes();
    assert_eq!(app.process_update_due, Some(retry));
    app.flush_alerts().unwrap();
    assert!(app.pending_alerts.is_empty());
    assert_eq!(
        handle
            .snapshot()
            .events
            .iter()
            .filter(|e| e.get("update_id").is_some())
            .count(),
        1
    );
}
