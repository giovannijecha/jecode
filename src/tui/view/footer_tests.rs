use super::*;
use crate::{
    context::Status,
    tui::{selector::Selector, theme::WARNING},
};
fn with_status(tokens: usize, capacity: Option<usize>) -> State {
    State {
        context: Some(Status {
            tokens: Some(tokens),
            capacity,
            auto_compact: 80,
            pending: None,
        }),
        ..State::default()
    }
}

#[test]
fn footer_preserves_mode_effort_project_and_context_on_both_sizes() {
    let mut state = with_status(510, Some(1000));
    state.effort = "high".into();
    for width in [44, 80, 100, 120] {
        state.width = width;
        let lines = footer::rows(
            &state,
            "provider/assistant-large-preview-2026-10",
            "~/Projects/engineering/large-workspace/jecode",
            width,
        );
        assert!(lines.iter().all(|l| text::cells(&l.plain()) <= width));
        let text = lines.iter().map(Line::plain).collect::<Vec<_>>().join(" ");
        for fact in [
            state.mode.name(),
            "jecode",
            "2026-10",
            "high",
            "51% context",
        ] {
            assert!(text.contains(fact), "{text}");
        }
    }
}
#[test]
fn context_marks_unknown_estimated_and_near_threshold_values() {
    let facts = |s: &State| footer::rows(s, "a/b", "dir", 80).pop().unwrap();
    let mut state = with_status(0, None);
    assert!(facts(&state).plain().contains("? context"));
    state.context.as_mut().unwrap().capacity = Some(1000);
    state.context.as_mut().unwrap().auto_compact = 2;
    assert!(!facts(&state).spans.iter().any(|s| s.style == WARNING));
    state.context.as_mut().unwrap().pending = Some(810);
    let row = facts(&state);
    assert!(row.plain().contains("~81% context"));
    assert!(row.spans.iter().any(|s| s.style == WARNING));
}
#[test]
fn opening_a_panel_during_a_turn_keeps_session_facts() {
    let mut state = with_status(200, Some(1000));
    state.activity = Some(crate::tui::activity::Activity::new());
    state.selector = Some(Selector::commands(|_| false));
    for width in [44, 80, 100] {
        state.width = width;
        state.height = 12;
        let frame = composer_frame(&state, "provider/model", "dir");
        assert!(frame.live.last().unwrap().plain().contains("20% context"));
        assert!(frame.live.iter().any(|r| r.plain().contains("dir")));
        assert!(
            frame
                .live
                .iter()
                .all(|r| r.background.is_none() || focused(r))
        );
    }
}
#[test]
fn the_directory_reads_relative_to_home() {
    let home = Some(r"C:\Users\me");
    assert_eq!(
        footer::home_relative(r"C:\Users\me\Projects\app", home),
        r"~\Projects\app"
    );
    assert_eq!(footer::home_relative(r"C:\Users\me", home), "~");
    assert_eq!(
        footer::home_relative(r"C:\Users\meg\app", home),
        r"C:\Users\meg\app"
    );
    assert_eq!(footer::home_relative(r"D:\work", home), r"D:\work");
    assert_eq!(
        footer::home_relative("/home/me/app", Some("/home/me/")),
        "~/app"
    );
    assert_eq!(footer::home_relative(r"C:\app", None), r"C:\app");
}

#[test]
fn short_viewports_keep_the_input_and_caret_before_the_footer() {
    let mut state = with_status(61_000, Some(100_000));
    state.height = 3;
    state.editor.insert("draft");
    let frame = composer_frame(&state, "provider/model", r"C:\project");
    assert_eq!(frame.live.len(), 3);
    let (row, _) = frame.cursor.unwrap();
    assert!(frame.live[row].plain().contains("draft"));
    assert!(frame.live.iter().all(|line| !line.plain().contains("61%")));
}
