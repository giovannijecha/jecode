use super::Terminal;
use crate::{
    events::Event,
    tui::{activity::Activity, render::Renderer, state::State},
};
use std::time::Duration;

pub(super) fn console() {
    let terminal = Terminal::open().unwrap();
    let (width, height) = terminal.size;
    let activity = Activity::with_elapsed(Duration::from_secs(70 * 60));
    let started = activity.started;
    let mut state = State {
        activity: Some(activity),
        width,
        height,
        ..State::default()
    };
    let mut rows = Vec::new();
    // Phases never restart the turn's timer, which reads in hours past 60 minutes.
    for event in [
        Event::Preparing,
        Event::Waiting {
            model: "fixture/model".into(),
        },
        Event::Reasoning,
        Event::Working,
        Event::Streaming {
            text: "Native response".into(),
        },
        Event::Recovering {
            attempt: 1,
            delay: Duration::from_secs(2),
            error: "fixture".into(),
            reason: None,
        },
    ] {
        state.event(event);
        let activity = state.activity.as_ref().unwrap();
        assert_eq!(activity.started, started);
        let row = crate::tui::view::composer_frame(&state, "fixture/model", "project")
            .live
            .remove(0);
        assert!(row.plain().contains("1h 10m"), "{}", row.plain());
        rows.push(row);
    }
    super::paint(&mut Renderer::new(), rows, width, height);

    drop(terminal);
}
