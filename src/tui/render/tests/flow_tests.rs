use super::resize_tests::{drain, geometry, step};
use super::*;
use crate::tui::{display::Display, viewport::Scroll};
use std::time::{Duration, Instant};

#[test]
fn a_growing_trace_preserves_a_reading_anchor_and_stays_one_row_after_resize() {
    for light in [false, true] {
        crate::tui::theme::set_light(light);
        let mut state = State {
            width: 80,
            height: 16,
            ..State::default()
        };
        let mut screen = Screen::new(state.width, state.height);
        let mut display = Display::new((state.width, state.height));
        let now = Instant::now();
        for n in 0..50 {
            state.message(
                crate::tui::state::Kind::Assistant,
                &format!("paragraph {n}"),
            );
        }
        state.begin_tool_turn();
        start(&mut state, "first");
        finish(&mut state, "first", "not for display");
        step(&mut display, &mut screen, &state, now);
        drain(&mut display, &mut screen, &state, now);
        assert_eq!(screen.visible().matches('↳').count(), 1);
        display.scroll(Scroll::Rows(-20));
        step(&mut display, &mut screen, &state, now);
        let anchor = screen
            .visible()
            .lines()
            .find(|line| line.contains("paragraph"))
            .unwrap()
            .trim()
            .to_owned();
        for n in 0..200 {
            let id = format!("test {n}");
            start(&mut state, &id);
            finish(&mut state, &id, "not for display");
        }
        state.close_tools();
        state.finish_tool_turn();
        step(&mut display, &mut screen, &state, now);
        drain(&mut display, &mut screen, &state, now);
        assert!(screen.visible().contains(&anchor));
        geometry(&mut screen, &mut state, &mut display, 44, 12, now);
        let settled = now + Duration::from_secs(1);
        step(&mut display, &mut screen, &state, settled);
        drain(&mut display, &mut screen, &state, settled);
        assert!(screen.visible().contains(&anchor));
        display.scroll(Scroll::End);
        step(&mut display, &mut screen, &state, settled);
        let visible = screen.visible();
        assert_eq!(visible.matches('↳').count(), 1, "{visible}");
        assert!(visible.contains("bash test 199") && visible.contains("exit 0"));
        assert!(!visible.contains("not for display"));
        assert!(screen.history.is_empty());
    }
    crate::tui::theme::set_light(false);
}
