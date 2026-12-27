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
