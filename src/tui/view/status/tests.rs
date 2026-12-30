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
fn running_tools_keep_the_turn_phase_without_per_tool_labels() {
    use crate::{events::Event, json::Value};
    let mut state = State {
        activity: Some(Activity::new()),
        ..State::default()
    };
    for (id, name, args) in [
        (
            "a",
            "process",
            Value::object([
                ("action", Value::string("poll")),
                ("process_id", Value::string("process-123")),
            ]),
        ),
        (
            "b",
            "read",
            Value::object([("path", Value::string("a.rs"))]),
        ),
    ] {
        state.event(Event::ToolStarted {
            id: id.into(),
            name: name.into(),
            arguments: args,
        });
    }
    assert_eq!(verb(&state), "Working");
    for columns in [40, 80] {
        let line = shown(&state, columns);
        let plain = line.plain();
        assert!(plain.starts_with("Working"), "{plain}");
        assert!(
            !plain.contains('↳') && !plain.contains("Polling") && !plain.contains("process-123")
        );
        assert!(text::cells(&plain) <= columns);
    }
    state.event(Event::ToolFinished {
        id: "b".into(),
        name: "read".into(),
        summary: "done".into(),
        result: Value::object([]),
    });
    assert_eq!(verb(&state), "Working");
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
