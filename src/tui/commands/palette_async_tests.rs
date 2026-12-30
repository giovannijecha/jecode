use super::*;

#[test]
fn queued_exit_waits_for_operational_panels_to_close() {
    let (home, project) = (Directory::new(), Directory::new());
    let mut app = drafted(&home, &project);
    app.state.queue.push("/exit").unwrap();
    app.dispatch("/mode".into()).unwrap();
    app.poll().unwrap();
    assert!(!app.exit_requested, "exited while reading /mode");
    assert!(app.state.queue.has_queued());
    key(&mut app, ESC, 0);
    app.poll().unwrap();
    assert!(app.exit_requested);
    assert!(!app.state.queue.has_queued());
}
