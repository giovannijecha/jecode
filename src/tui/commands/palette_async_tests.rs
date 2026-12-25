use super::*;

#[test]
fn queued_exit_waits_for_operational_panels_to_close() {
    let (home, project) = (Directory::new(), Directory::new());
    for command in ["/process", "/agents", "/todo"] {
        let mut app = drafted(&home, &project);
        app.state.queue.push("/exit").unwrap();
        app.dispatch(command.into()).unwrap();
        app.poll().unwrap();
        assert!(!app.exit_requested, "exited while reading {command}");
        assert!(app.state.queue.has_queued());
        key(&mut app, ESC, 0);
        app.poll().unwrap();
        assert!(app.exit_requested);
        assert!(!app.state.queue.has_queued());
    }
}

#[test]
fn a_withdrawn_question_leaves_esc_with_the_composer_after_one_poll() {
    let (home, project) = (Directory::new(), Directory::new());
    let mut app = drafted(&home, &project);
    let before = app.state.editor.clone();
    let request = question();
    assert!(app.question_observer.begin(request.clone()).unwrap());
    app.refresh_question();
    key(&mut app, ESC, 0);
    app.question_observer.complete(&request.id);
    app.poll().unwrap();
    assert!(app.state.ask_panel.is_none());
    key(&mut app, ESC, 0);
    assert!(!commands_open(&app));
    assert_eq!(app.state.editor, before);
}
