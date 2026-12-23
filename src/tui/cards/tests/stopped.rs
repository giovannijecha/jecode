use super::*;
use crate::tui::theme::{BADGE_WARN, Style, WARNING};

/// Each single-file call that can be unavailable in Inspect, with arguments that
/// would otherwise draw a diff or a written file.
fn calls() -> Vec<(&'static str, Value)> {
    vec![
        (
            "edit",
            Value::object([
                ("path", Value::string("session.rs")),
                (
                    "edits",
                    Value::Array(vec![Value::object([
                        ("old_text", Value::string("before")),
                        ("new_text", Value::string("after")),
                    ])]),
                ),
            ]),
        ),
        (
            "write",
            Value::object([
                ("path", Value::string("session.rs")),
                ("content", Value::string("after")),
            ]),
        ),
        ("read", args("path", "session.rs")),
        ("bash", args("command", "cargo test")),
    ]
}

fn ink(rows: &[crate::tui::line::Line], words: &str) -> Option<Style> {
    rows.iter()
        .flat_map(|row| &row.spans)
        .find(|span| span.text.contains(words))
        .map(|span| span.style)
}

#[test]
fn a_call_that_never_ran_is_stopped_says_why_and_shows_no_work() {
    let result = crate::mode::Mode::unavailable("This action");
    for (name, arguments) in calls() {
        for expanded in [false, true] {
            let rows = draw(
                name,
                &arguments,
                Some(&result),
                None,
                100,
                &Presentation {
                    expanded,
                    ..Presentation::default()
                },
            );
            let text = plain(&rows);
            assert_eq!(rows[0].spans[0].background, Some(BADGE_WARN), "{text}");
            // The first segment is the marker; its detail remains quiet.
            assert!(
                rows.iter()
                    .flat_map(|row| &row.spans)
                    .any(|span| span.style == WARNING && span.text.contains("Not run")),
                "{name}: {text}"
            );
            assert_eq!(ink(&rows, "unavailable in Inspect"), Some(DIM));
            for invented in [
                "+1",
                "−1",
                "Wrote",
                "0 lines",
                "Done",
                "after",
                "\"outcome\"",
            ] {
                assert!(
                    !text.contains(invented),
                    "{name} invented {invented}: {text}"
                );
            }
        }
    }
}
