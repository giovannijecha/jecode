use super::*;
use crate::tools::processes::Window;

#[test]
fn mute_in_the_list_and_unmute_in_a_paused_log_leave_the_draft_and_anchor_alone() {
    let directory = Directory::new();
    let command = "seq 1 200 >&2; until [ -e never ]; do sleep 0.02; done";
    let monitor = tool_call(
        "watch",
        "bash",
        Value::object([
            ("command", Value::string(command)),
            ("wait_ms", Value::number(0)),
            (
                "notify",
                Value::object([("prefix", Value::string("WATCH"))]),
            ),
        ]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![monitor])),
        (200, completion("Watching.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Watch.");
    wait_until(&mut app, |app| app.worker.is_none());
    let observer = app.process_observer.clone();
    let id = observer.processes().unwrap()[0].id.clone();
    wait_until(&mut app, |_| {
        observer
            .read(&id, 1, Window::Tail)
            .is_ok_and(|page| page.text.ends_with("200\n"))
    });
    app.state.width = 44;
    app.state.editor.insert("unsent draft");
    let history = app.state.history.snapshot();
    app.open_processes("");
    assert!(frame(&app).join("\n").contains("m mute"));
    app.input(Decoded::Paste("m".into())).unwrap();
    assert_eq!(observer.processes().unwrap()[0].alerts, Some(true));
    key(&mut app, 68, 4);
    app.input(Decoded::Text("m".into())).unwrap();
    assert_eq!(observer.processes().unwrap()[0].alerts, Some(true));
    assert!(panel(&app).confirm_stop.is_some());
    key(&mut app, ESC, 0);

    let mut decoder = crate::tui::keys::Decoder::default();
    for input in decoder.key(terminal::Key {
        code: 77,
        modifiers: 0,
        character: b'm' as u16,
    }) {
        app.input(input).unwrap();
    }
    assert_eq!(observer.processes().unwrap()[0].alerts, Some(false));
    assert!(frame(&app).join("\n").contains("m unmute"));
    key(&mut app, 13, 0);
    key(&mut app, 9, 0);
    key(&mut app, 36, 0);
    let page = view::process_log_rows(&app.state).1;
    key(&mut app, 34, 0);
    assert_eq!(stream(&app).offset, page);
    let anchor = stream(&app).anchor;
    assert!(anchor > 0);
    for input in decoder.bytes(b"M") {
        app.input(input).unwrap();
    }
    assert_eq!(observer.processes().unwrap()[0].alerts, Some(true));
    assert_eq!(logs(&app).stream, 1);
    assert!(!stream(&app).follow);
    assert_eq!(stream(&app).anchor, anchor);
    assert!(frame(&app).join("\n").contains("alerts on · paused"));
    app.input(Decoded::Scroll(-1)).unwrap();
    assert_eq!(stream(&app).offset, page - 1);
    key(&mut app, ESC, 0);
    assert_eq!(panel(&app).selected_monitor(), Some((id.as_str(), true)));
    key(&mut app, 68, 4);
    key(&mut app, 13, 0);
    wait_until(&mut app, |app| {
        app.refresh_processes(true);
        !panel(app).selected_process().unwrap().active()
    });
    assert!(!frame(&app).join("\n").contains("m mute"));
    key(&mut app, ESC, 0);
    assert_eq!(app.state.editor.prompt().text, "unsent draft");
    assert_eq!(app.state.history.snapshot(), history);
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn the_list_keeps_recent_commands_and_an_open_final_log() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    bash(
                        "server",
                        "printf 'ready\\n'; until [ -e finish ]; do sleep 0.02; done; printf 'final\\n'; exit 7",
                        true,
                    ),
                    bash("short", "printf short", false),
                    bash("foreground", "printf foreground", false),
                ],
            ),
        ),
        (200, completion("Started.", vec![])),
        (200, completion("It failed.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Start.");
    wait_until(&mut app, |app| app.worker.is_none());
    app.open_processes("");
    assert_eq!(panel(&app).processes.len(), 3);
    assert!(panel(&app).processes[0].active());
    // The latest finished process comes first after the active ones.
    assert_eq!(panel(&app).processes[1].command, "printf foreground");
    assert_eq!(panel(&app).processes[2].label(), "exited 0");
    let list = frame(&app).join("\n");
    assert!(list.contains("1 running · 2 recent"), "{list}");
    assert!(list.contains("exited 0"), "{list}");
    assert!(list.contains("Ctrl+D stop"), "{list}");
    let id = panel(&app).processes[0].id.clone();
    key(&mut app, 13, 0);
    create(&directory, "finish");
    wait_until(&mut app, |app| {
        app.refresh_processes(true);
        panel(app)
            .selected_process()
            .is_some_and(|p| p.label() == "exited 7")
    });
    assert_eq!(logs(&app).id, id);
    assert!(stream(&app).text().ends_with("ready\nfinal\n"));
    assert!(frame(&app).iter().any(|line| line.trim() == "final"));
    // The long command title takes the bottom rule first; with room the
    // final status shows as its aside.
    app.state.width = 160;
    let rule = frame(&app)
        .into_iter()
        .find(|line| line.starts_with("─ Processes"));
    assert!(
        rule.is_some_and(
            |rule| rule.contains("exited 7 · ") && rule.contains(&format!(" · {id} ─"))
        )
    );
    app.state.width = 80;
    key(&mut app, ESC, 0);
    assert!(panel(&app).logs.is_none());
    let list = frame(&app).join("\n");
    assert!(list.contains("3 recent"), "{list}");
    assert!(list.contains("exited 7"), "{list}");
    // A finished process offers its output and nothing to stop.
    key(&mut app, 40, 0);
    assert!(!frame(&app).join("\n").contains("Ctrl+D stop"));
    key(&mut app, 68, 4);
    assert!(panel(&app).confirm_stop.is_none());
    key(&mut app, 13, 0);
    assert!(logs(&app).process.as_ref().is_some_and(|p| !p.active()));
    wait_until(&mut app, |app| {
        app.worker.is_none()
            && app
                .state
                .rows()
                .iter()
                .flatten()
                .any(|row| row.plain() == "● It failed.")
    });
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn stopping_from_a_paused_log_preserves_the_draft_and_the_active_turn() {
    let directory = Directory::new();
    let fixture = running_turn();
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Start.");
    let observer = app.process_observer.clone();
    wait_until(&mut app, |_| {
        observer.processes().is_some_and(|processes| {
            processes.first().is_some_and(|process| {
                observer
                    .read(&process.id, 0, Window::Tail)
                    .is_ok_and(|page| page.text.ends_with("29999\n30000\n"))
            })
        })
    });
    let id = observer.processes().unwrap()[0].id.clone();
    let history = app.state.history.snapshot();
    app.state.editor.insert("keep this draft");
    app.state.queue.push("keep this queued prompt").unwrap();
    app.state.queue.pause();
    app.open_processes(&id);
    key(&mut app, UP, 0);
    let anchor = stream(&app).anchor;
    assert!(!stream(&app).follow);

    // Both cancellation keys leave the same paused log and live process.
    for cancel in [(ESC, 0), (67, 4)] {
        key(&mut app, 68, 4);
        assert_eq!(panel(&app).confirm_stop.as_ref().unwrap().id, id);
        app.input(Decoded::Scroll(-10)).unwrap();
        key(&mut app, cancel.0, cancel.1);
        assert!(panel(&app).confirm_stop.is_none());
        assert_eq!(logs(&app).id, id);
        assert_eq!(stream(&app).anchor, anchor);
        assert!(observer.processes().unwrap()[0].active());
    }
    key(&mut app, 68, 4);
    key(&mut app, 13, 0);
    wait_until(&mut app, |app| {
        app.refresh_processes(true);
        panel(app)
            .selected_process()
            .is_some_and(|p| p.status == "stopped")
    });
    assert!(
        panel(&app)
            .processes
            .iter()
            .any(|process| process.id == id && !process.active())
    );
    assert!(!stream(&app).follow);
    assert_eq!(stream(&app).anchor, anchor);
    assert!(app.worker.is_some() && app.agent.is_none());
    assert!(!app.state.activity.as_ref().unwrap().stopping);
    assert_eq!(app.state.editor.prompt().text, "keep this draft");
    assert_eq!(app.state.history.snapshot(), history);
    assert!(!app.state.queue.is_empty());

    create(&directory, "turn");
    wait_until(&mut app, |app| app.worker.is_none());
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn a_legacy_confirmation_does_not_follow_a_missing_or_replaced_application() {
    let app = Process {
        id: "persistent-1-2-3".into(),
        command: "Legacy · app.exe".into(),
        status: "running",
        started: Instant::now(),
        exit_code: None,
        error: None,
        finished: None,
        awaited: false,
        alerts: None,
        root: None,
    };
    for id in ["persistent-4-5-6", "persistent-1-2-3"] {
        let mut panel = Panel::new(vec![app.clone()]);
        panel.confirm_stop = Some(app.clone());
        assert!(panel.update(vec![Process {
            id: id.into(),
            command: "Legacy · other.exe".into(),
            ..app.clone()
        }]));
        assert!(panel.confirm_stop.is_none());
    }
}

#[test]
fn a_finished_confirmation_never_stops_the_next_process() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    bash(
                        "first",
                        "until [ -e finish-first ]; do sleep 0.02; done",
                        true,
                    ),
                    bash(
                        "second",
                        "until [ -e finish-second ]; do sleep 0.02; done",
                        true,
                    ),
                ],
            ),
        ),
        (200, completion("Started.", vec![])),
        (200, completion("The first ended.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Start.");
    wait_until(&mut app, |app| app.worker.is_none());
    app.open_processes("");
    assert_eq!(panel(&app).processes.len(), 2);
    let first = panel(&app).processes[0].id.clone();
    let second = panel(&app).processes[1].id.clone();
    key(&mut app, 68, 4);
    create(&directory, "finish-first");
    wait_until(&mut app, |app| {
        app.refresh_processes(true);
        panel(app)
            .confirm_stop
            .as_ref()
            .is_some_and(|p| !p.active())
    });
    assert_eq!(panel(&app).confirm_stop.as_ref().unwrap().id, first);
    // The selection stays on the process the confirmation was for.
    assert_eq!(panel(&app).selected_process().unwrap().id, first);
    key(&mut app, 13, 0);
    assert!(panel(&app).confirm_stop.is_none());
    assert_eq!(panel(&app).processes[0].id, second);
    assert!(panel(&app).processes[0].active());
    wait_until(&mut app, |app| {
        app.worker.is_none()
            && app
                .state
                .rows()
                .iter()
                .flatten()
                .any(|row| row.plain() == "● The first ended.")
    });

    // The explicit command uses the same local path, with no new model call.
    key(&mut app, ESC, 0);
    submit(&mut app, &format!("/process stop {second}"));
    wait_until(&mut app, |app| {
        app.refresh_processes(true);
        panel(app).processes.iter().all(|p| !p.active())
    });
    for _ in 0..5 {
        app.poll().unwrap();
        thread::sleep(Duration::from_millis(10));
    }
    assert!(app.worker.is_none(), "a requested stop starts no turn");
    assert_eq!(fixture.finish().len(), 3);
}
