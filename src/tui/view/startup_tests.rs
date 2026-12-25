use super::*;
use crate::tui::{state::Kind, theme};

#[test]
fn startup_opens_on_the_dock_and_the_first_message_uses_row_zero() {
    for light in [false, true] {
        theme::set_light(light);
        for (width, height) in [(44, 12), (80, 24), (100, 32)] {
            let mut state = State {
                width,
                height,
                ..State::default()
            };
            let empty = frame(&state, "fixture/model", "folder");
            assert!(empty.header.is_empty());
            assert!(
                empty.live[..empty.composer]
                    .iter()
                    .all(|line| line.plain().trim().is_empty())
            );
            assert!(empty.cursor.is_some());
            state.message(Kind::User, "First request");
            let started = frame(&state, "fixture/model", "folder");
            assert!(started.header.is_empty());
            assert!(started.live[0].plain().contains("First request"));
        }
    }
    theme::set_light(false);
}
