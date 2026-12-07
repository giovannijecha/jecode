use super::*;
use crate::{goal::Goal, tui::activity::Activity};

fn goal(status: Status) -> Goal {
    Goal {
        objective: "Verify the export".into(),
        status,
        detail: None,
        revision: 1,
        turns: 4,
        started: 0,
        updated: 0,
    }
}

#[test]
fn goal_tag_stays_on_the_status_row_with_its_state_ink_and_no_surface() {
    let mut state = State::default();
    let states = [
        (Status::Active, "active", ACCENT),
        (Status::Paused, "paused", WARNING),
        (Status::Blocked, "blocked", BAD),
        (Status::Completed, "complete", GOOD),
    ];
    for (status, word, ink) in states {
        state.goal = Some(goal(status));
        for width in [40, 44, 80, 120] {
            let tag = format!("Goal {word}");
            let idle = row(&state, width, true);
            assert_eq!(idle.plain().trim(), tag);
            assert_eq!(text::cells(&idle.plain()), width - 2);
            assert_eq!(style_of(&idle, word), Some(ink));
            assert_eq!(style_of(&idle, "Goal "), Some(MUTED));
            assert!(idle.spans.iter().all(|span| span.background.is_none()));
            state.activity = Some(Activity::new());
            state.status = "Fixing attachment paths".into();
            let working = row(&state, width, true).plain();
            assert!(
                working.ends_with(&tag) && working.contains("Fixing atta"),
                "{working}"
            );
            state.recovery = Some(Feedback::progress(
                Kind::Warning,
                "Rate limited · attempt 2 · Fixture",
            ));
            let retry = row(&state, width, true).plain();
            assert!(
                retry.contains("Retrying") && retry.ends_with(&tag),
                "{retry}"
            );
            state.clear_progress();
            state.activity = None;
            state.ending = Some(Feedback::ending(
                Ending::Stopped,
                "3.6s · your next message continues from here",
            ));
            let stopped = row(&state, width, true).plain();
            assert!(
                stopped.starts_with("■  Stopped") && stopped.ends_with(&tag),
                "{stopped}"
            );
            state.ending = None;
        }
    }
}

#[test]
fn goal_notice_suppresses_its_tag_but_yields_to_a_waiting_action() {
    let mut state = State {
        goal: Some(goal(Status::Active)),
        ..State::default()
    };
    state.notify_copy(Feedback::result(Kind::Notice, "Copied"));
    let copied = row(&state, 80, true).plain();
    assert!(copied.starts_with("✓  Copied") && copied.ends_with("Goal active"));
    state.copy_notice = None;
    state.notify(Feedback::result(Kind::Notice, "Goal resumed").about_goal());
    assert_eq!(row(&state, 80, true).plain(), "✓  Goal resumed");
    state.question = Some(crate::ask::Request::parse("call", &crate::json::parse(r#"{"questions":[{"id":"q","title":"Archive","question":"Which archive?","options":[{"id":"all","label":"All"},{"id":"one","label":"Latest"}]}]}"#).unwrap()).unwrap());
    let wide = row(&state, 80, true).plain();
    assert!(
        wide.starts_with("?  Waiting for you") && wide.ends_with("/ask answer   Goal active"),
        "{wide}"
    );
    for width in [40, 44] {
        let narrow = row(&state, width, true).plain();
        assert!(
            narrow.starts_with("?  Waiting for you") && narrow.ends_with("/ask answer"),
            "{narrow}"
        );
        assert!(!narrow.contains("Goal"));
    }
}
