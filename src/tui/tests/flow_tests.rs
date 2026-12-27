use super::*;

#[test]
fn queued_exit_waits_for_completion_and_quit_alias_uses_the_same_path() {
    for command in ["/exit", "/QuIt"] {
        let directory = Directory::new();
        let fixture = HttpFixture::new(vec![(200, completion("Finished.", vec![]))]);
        let mut app = app(&directory, &fixture);
        submit(&mut app, "Finish the request");
        submit(&mut app, command);
        assert!(!app.exit_requested);
        assert_eq!(app.state.queue.messages()[0].text, command);
        finish(&mut app);
        assert!(app.exit_requested);
        assert!(rows(&app).iter().any(|row| row == "assistant: Finished."));
        assert_eq!(fixture.finish().len(), 1);
    }
}

#[test]
fn queued_exit_pauses_when_the_active_turn_fails() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(
        401,
        Value::object([(
            "error",
            Value::object([("message", Value::string("Fixture rejection"))]),
        )]),
    )]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Fail the request");
    submit(&mut app, "/exit");
    finish(&mut app);
    assert!(!app.exit_requested);
    assert_eq!(app.state.queue.paused.as_ref().unwrap().text, "/exit");
    assert!(app.state.queue.messages().is_empty());
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn prompt_stays_retryable_when_project_instructions_cannot_be_read() {
    let directory = Directory::new();
    fs::write(directory.path().join("AGENTS.md"), [0xff, 0xfe]).unwrap();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    submit(&mut app, "Inspect the project");
    assert!(app.worker.is_none());
    assert_eq!(app.state.editor.text, "Inspect the project");
    assert!(app.state.queue.paused.is_none());
    assert!(app.state.notice.as_ref().unwrap().text.contains("UTF-8"));
    assert!(fixture.finish().is_empty());
}

#[test]
fn multiline_draft_starting_with_slash_sends_as_a_normal_prompt() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("Understood.", vec![])),
        (200, completion("Also understood.", vec![])),
    ]);
    let mut app = app(&directory, &fixture);
    let short = "/model and /effort should stay selectable\nbefore the first prompt.";
    submit(&mut app, short);
    finish(&mut app);
    assert!(app.state.notice.is_none());
    assert!(rows(&app).iter().any(|row| row == "assistant: Understood."));

    let folded =
        "/model and /effort notes\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9";
    app.state.editor.compose(folded, false);
    assert!(app.state.editor.folded());
    assert!(!app.submit().unwrap());
    finish(&mut app);
    assert!(app.state.notice.is_none());
    assert!(
        rows(&app)
            .iter()
            .any(|row| row == "assistant: Also understood.")
    );
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
}
