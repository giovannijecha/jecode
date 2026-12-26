use super::*;
use crate::tui::activity::Activity;
fn shown(state: &State, columns: usize) -> Line {
    row(state, columns)
}
#[test]
fn results_do_not_replace_live_activity_and_errors_keep_their_action() {
    let mut state = State {
        activity: Some(Activity::new()),
        ..State::default()
    };
    state.notify(Feedback::result(Kind::Error, "Sign-in expired").action("/settings", "Providers"));
    state.notify_copy(Feedback::result(Kind::Notice, "Copied"));
    for width in [44, 80, 120] {
        let line = notice(&state, width).unwrap();
        assert!(line.plain().contains("/settings Providers"));
        assert!(line.spans.iter().any(|s| s.style == BAD));
        assert!(text::cells(&line.plain()) <= width);
        assert!(shown(&state, width).plain().contains("Esc"));
    }
}
#[test]
fn live_status_is_neutral_and_keeps_recovery_information() {
    let mut state = State {
        activity: Some(Activity::new()),
        ..State::default()
    };
    state.event(crate::events::Event::Recovering {
        attempt: 2,
        delay: std::time::Duration::from_millis(3500),
        error: "HTTP 429".into(),
        reason: Some(crate::backend::FailureReason::RateLimited),
    });
    let line = shown(&state, 100);
    assert!(line.plain().starts_with("Retrying"));
    assert!(line.plain().contains("attempt 2"));
    assert!(line.spans.iter().any(|s| s.style == WARNING));
}
#[test]
fn changed_value_still_has_emphasis_without_a_success_icon() {
    let mut s = State::default();
    s.notify(Feedback::result(Kind::Notice, "Mode: Inspect → Full").change());
    let line = notice(&s, 80).unwrap();
    assert!(line.plain().contains("Inspect → Full"));
    assert_eq!(style_of(&line, "Full"), Some(STRONG));
}
#[test]
fn editing_dismisses_visible_warnings_but_keeps_errors() {
    let mut state = State::default();
    state.notify(Feedback::result(Kind::Error, "Autosave failed"));
    state.dismiss_on_edit();
    assert!(
        notice(&state, 80)
            .unwrap()
            .plain()
            .contains("Autosave failed")
    );
    state.sent();
    assert!(state.notice.is_none());
    state.notify(Feedback::result(Kind::Warning, "No model"));
    assert!(notice(&state, 80).unwrap().plain().contains("No model"));
    state.dismiss_on_edit();
    assert!(state.notice.is_none());
}

#[test]
fn tool_labels_ignore_presentation_metadata_and_use_a_verb_and_a_short_target() {
    let arguments = |pairs: &[(&str, &str)]| {
        Value::Object(
            pairs
                .iter()
                .map(|(key, value)| ((*key).into(), Value::string(*value)))
                .collect(),
        )
    };
    for (name, pairs, label) in [
        (
            "bash",
            vec![("command", "cargo test auth")],
            "Running cargo test auth",
        ),
        (
            "bash",
            vec![("command", "cargo test auth\necho done")],
            "Running cargo test auth",
        ),
        (
            "read",
            vec![("path", "src/tui/view/status.rs")],
            "Reading status.rs",
        ),
        (
            "read",
            vec![("path", "skill:review/SKILL.md")],
            "Loading skill review",
        ),
        (
            "edit",
            vec![("path", r"C:\repo\main.rs")],
            "Editing main.rs",
        ),
        ("write", vec![("path", "NOTES.md")], "Writing NOTES.md"),
        ("list", vec![], "Listing ."),
        ("list", vec![("path", "src/tools")], "Listing tools"),
        (
            "search",
            vec![("query", "Cancellation")],
            "Searching Cancellation",
        ),
        ("search", vec![("query", "needle")], "Searching needle"),
        (
            "web",
            vec![("action", "fetch"), ("url", "https://docs.rs/serde?x=1")],
            "Fetching docs.rs",
        ),
        (
            "browser",
            vec![
                ("action", "open"),
                (
                    "url",
                    "http://user:fixture@localhost:3000/private?token=hidden",
                ),
            ],
            "Browsing localhost:3000",
        ),
        (
            "process",
            vec![("action", "poll"), ("process_id", "p3")],
            "Polling p3",
        ),
        (
            "web",
            vec![("url", "https://user:fixture@docs.example/#private")],
            "Fetching docs.example",
        ),
        (
            "browser",
            vec![("url", "data:text/plain,private")],
            "Browsing",
        ),
        ("process", vec![("action", "list")], "Listing processes"),
        ("custom", vec![], "Running custom"),
    ] {
        assert_eq!(tool_label(name, &arguments(&pairs)), label);
    }
    let long = "x".repeat(60);
    assert_eq!(
        text::cells(&tool_label("bash", &arguments(&[("command", &long)]))),
        8 + TARGET
    );
    // A multi-file edit counts its files; one entry names its file.
    let files = |paths: &[&str]| {
        let files = paths
            .iter()
            .map(|path| Value::object([("path", Value::string(*path))]))
            .collect();
        Value::object([("files", Value::Array(files))])
    };
    assert_eq!(
        tool_label("edit", &files(&["src/a.rs", "src/b.rs", "c.rs"])),
        "Editing 3 files"
    );
    assert_eq!(tool_label("edit", &files(&["src/a.rs"])), "Editing a.rs");
    assert_eq!(
        tool_label(
            "read",
            &Value::object([("path", Value::string("src/a.rs"))])
        ),
        "Reading a.rs"
    );
}

#[test]
fn multiple_live_tools_show_a_count_until_only_one_remains() {
    use crate::events::Event;
    let mut state = State {
        activity: Some(Activity::new()),
        ..State::default()
    };
    for (id, path) in [("a", "src/first.rs"), ("b", "src/second.rs")] {
        state.event(Event::ToolStarted {
            id: id.into(),
            name: "read".into(),
            arguments: Value::object([("path", Value::string(path))]),
        });
    }
    assert_eq!(verb(&state), "2 tools running");
    for columns in [40, 80] {
        let line = shown(&state, columns);
        assert!(line.plain().contains("2 tools running"), "{}", line.plain());
        assert!(text::cells(&line.plain()) <= columns);
    }
    state.event(Event::ToolFinished {
        id: "b".into(),
        name: "read".into(),
        summary: "done".into(),
        result: Value::object([]),
    });
    assert_eq!(verb(&state), "Reading first.rs");
}

#[test]
fn a_copy_receipt_cannot_hide_a_blocking_recovery_action() {
    let mut state = State::default();
    state.notify(
        Feedback::ending(crate::tui::feedback::Ending::Failed, "Invalid key")
            .action("/settings", "update key"),
    );
    state.notify_copy(Feedback::result(Kind::Notice, "Copied"));
    let actual = notice(&state, 44).unwrap();
    assert!(actual.plain().contains("/settings update key"));
    assert!(!actual.plain().contains("Copied"));
}
