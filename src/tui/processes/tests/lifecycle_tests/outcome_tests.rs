//! Completion visibility and saved row time.

use super::*;

fn assert_completed_turns(app: &App) {
    assert!(matches!(
        app.state.items.last(),
        Some(Item::TurnSummary { .. })
    ));
    assert_eq!(
        app.state
            .items
            .iter()
            .filter(|item| matches!(item, Item::TurnSummary { .. }))
            .count(),
        2
    );
}

#[test]
fn a_failed_process_keeps_its_result_without_hiding_the_turn_summary() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![bash(
                    "start",
                    "printf 'broken\\n' >&2; until [ -e go ]; do sleep 0.02; done; exit 3",
                    true,
                )],
            ),
        ),
        (200, completion("Started.", vec![])),
        (200, completion("It failed.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Build.");
    wait_until(&mut app, |app| app.worker.is_none());
    create(&directory, "go");
    wait_until(&mut app, |app| completion_rows(app) == 1);
    let transcript = rows(&app);
    assert!(transcript.contains(" · exit 3"), "{transcript}");
    assert!(
        app.state.notice.is_none(),
        "completion must not create a notice"
    );
    wait_until(&mut app, |app| {
        app.worker.is_none() && rows(app).contains("It failed.")
    });
    assert_completed_turns(&app);
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(delivered(&requests[2].body));
}

#[test]
fn a_successful_process_keeps_the_turn_ending_visible() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![bash("start", GATED, true)])),
        (200, completion("Started.", vec![])),
        (200, completion("It passed.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Build.");
    wait_until(&mut app, |app| app.worker.is_none());
    create(&directory, "go");
    wait_until(&mut app, |app| completion_rows(app) == 1);
    assert!(
        app.state.notice.is_none(),
        "completion must not create a notice"
    );
    wait_until(&mut app, |app| app.worker.is_none());
    assert_completed_turns(&app);
    let requests = fixture.finish();
    assert!(delivered(&requests[2].body));
}

#[test]
fn a_saved_process_row_keeps_its_time_on_resume() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![bash("start", GATED, true)])),
        (200, completion("Started.", vec![])),
    ]);
    let mut app = session_app(&home, &directory, &fixture);
    submit(&mut app, "Build.");
    wait_until(&mut app, |app| app.worker.is_none());
    submit(&mut app, "/settings");
    create(&directory, "go");
    wait_until(&mut app, |app| completion_rows(app) == 1);
    let id = app.persistence.as_ref().unwrap().id();
    drop(app);

    let mut resumed = session_app(&home, &directory, &fixture);
    resumed.resume_session(&id);
    let elapsed = resumed.state.items.iter().find_map(|item| match item {
        Item::Tool {
            id, presentation, ..
        } if id.starts_with("process:") => Some(presentation.elapsed),
        _ => None,
    });
    assert!(elapsed.unwrap().is_some());
    fixture.finish();
}
