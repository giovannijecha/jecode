use super::*;
use crate::events::Event;
use crate::tui::line::Line;

fn start(state: &mut State, id: &str) {
    state.event(Event::ToolStarted {
        id: id.into(),
        name: "bash".into(),
        arguments: Value::object([("command", Value::string("fixture-command"))]),
    });
}
fn finish(state: &mut State, id: &str, output: &str) {
    state.event(Event::ToolFinished {
        id: id.into(),
        name: "bash".into(),
        summary: "exit 0".into(),
        result: Value::object([
            ("stdout", Value::string(output)),
            ("exit_code", Value::number(0)),
        ]),
    });
}
fn visible(state: &State) -> String {
    state
        .rows()
        .iter()
        .flatten()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn trace_groups_completed_calls_without_discarding_the_original_results() {
    let mut state = State::default();
    state.message(Kind::User, "Inspect the fixture.");
    for _ in 0..2 {
        start(&mut state, "same");
        finish(&mut state, "same", "one\ntwo\nthree\nfour\nretained detail");
    }
    state.message(Kind::Assistant, &"newer message\n".repeat(40));
    state.message(Kind::Notice, "Saved fixture export.");
    state.message(Kind::User, "Another request.");
    state.begin_tool_turn();
    start(&mut state, "future");
    let running = visible(&state);
    assert_eq!(running.matches('↳').count(), 1);
    assert_eq!(running.matches("bash fixture-command").count(), 2);
    finish(&mut state, "future", "one\ntwo\nthree\nfour\nfuture detail");
    let text = visible(&state);
    assert_eq!(text.matches('↳').count(), 2);
    assert!(!text.contains("detail"));
    for item in &state.items {
        if let Item::Tool {
            result: Some(result),
            ..
        } = item
        {
            let capture = result.get("stdout").and_then(Value::as_str).unwrap();
            assert!(capture.ends_with("detail"));
        }
    }
    state.close_tools();
    state.finish_tool_turn();
    assert_eq!(visible(&state), text);
}

#[test]
fn results_match_the_latest_unfinished_call_without_overwriting_earlier_results() {
    let mut state = State::default();
    state.begin_tool_turn();
    start(&mut state, "repeated");
    finish(&mut state, "repeated", "first result");
    start(&mut state, "repeated");
    finish(&mut state, "repeated", "second result");
    finish(&mut state, "repeated", "unexpected duplicate");
    assert_eq!(state.items.len(), 2);
    state.finish_tool_turn();
    let results: Vec<_> = state
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Tool {
                result: Some(value),
                ..
            } => value.get("stdout")?.as_str(),
            _ => None,
        })
        .collect();
    assert_eq!(results, ["first result", "second result"]);
}

#[test]
fn messages_are_distinguished_by_presentation_and_keep_their_original_content() {
    let mut state = State::default();
    state.message(Kind::User, "my request");
    state.message(Kind::Assistant, "**response**");
    let rows = state.rows();
    assert!(
        !rows
            .iter()
            .flatten()
            .any(|row| matches!(row.plain().as_str(), "You" | "Jecode"))
    );
    assert!(rows[0].iter().any(|row| row.plain() == "my request"
        && row.background.is_none()
        && row.spans[0].background == Some(crate::tui::theme::USER_SURFACE)));
    assert!(
        rows[1]
            .iter()
            .any(|row| row.plain() == "  response" && row.background.is_none())
    );
    assert!(matches!(&state.items[1], Item::Text { text, .. } if text == "**response**"));
}

#[test]
fn requests_highlight_only_text_and_draw_attachment_labels_as_chips() {
    use crate::tui::theme::{BADGE_IDLE, LIT, STRONG, USER_SURFACE};
    let mut state = State {
        width: 24,
        ..State::default()
    };
    state.message(
        Kind::User,
        "see [1# Image] and [2# File: wake.log] near [docs] [3# ]",
    );
    let rows = state.rows().remove(0);
    let plain: Vec<_> = rows
        .iter()
        .map(|row| row.plain().replace('\u{a0}', " "))
        .collect();
    assert_eq!(
        plain,
        ["see  Image  and", " wake.log  near [docs]", "[3# ]"]
    );
    assert!(rows.iter().all(|row| row.background.is_none()));
    assert_eq!(rows[0].spans[0].text, "see ");
    assert_eq!(rows[0].spans[0].style, STRONG);
    assert_eq!(rows[0].spans[0].background, Some(USER_SURFACE));
    let chips: Vec<_> = rows
        .iter()
        .flat_map(|row| &row.spans)
        .filter(|span| span.background == Some(BADGE_IDLE))
        .map(|span| (span.text.replace('\u{a0}', " "), span.style))
        .collect();
    assert_eq!(chips, [(" Image ".into(), LIT), (" wake.log ".into(), LIT)]);
}

#[test]
fn a_diagnostic_hangs_its_text_after_a_bad_cross() {
    use crate::tui::theme::{BAD, BODY};
    let mut state = State {
        width: 24,
        ..State::default()
    };
    state.diagnostic("OpenRouter HTTP 401: the key was rejected");
    let rows = state.rows().remove(0);
    let plain: Vec<_> = rows.iter().map(Line::plain).collect();
    assert_eq!(plain, ["✕ OpenRouter HTTP 401:", "  the key was rejected"]);
    assert_eq!(rows[0].spans[0].style, BAD.bold());
    assert_eq!(rows[0].spans[1].style, BODY);
}

#[test]
fn clearing_changes_the_display_generation_without_discarding_an_unsent_draft() {
    let mut state = State::default();
    state.editor.insert("kept draft");
    start(&mut state, "old");
    let generation = state.generation;
    state.clear();
    assert!(state.items.is_empty());
    assert_ne!(state.generation, generation);
    assert_eq!(state.editor.text, "kept draft");
    state.begin_tool_turn();
    start(&mut state, "new");
    finish(&mut state, "new", "fresh preview");
    assert!(visible(&state).starts_with("↳ bash fixture-command"));
    assert!(!visible(&state).contains("fresh preview"));
}

#[test]
fn captured_file_diff_stays_available_when_the_next_tool_starts() {
    let mut state = State::default();
    let before = "fn main() {\n    old();\n}\n";
    let after = "fn main() {\n    new();\n}\n";
    state.event(Event::ToolStarted {
        id: "edit".into(),
        name: "edit".into(),
        arguments: Value::object([("path", Value::string("fixture.rs"))]),
    });
    let change = crate::file_change::Change::between(Some(before), after).unwrap();
    state.event(Event::ToolChanged {
        id: "edit".into(),
        change: change.clone(),
    });
    state.event(Event::ToolFinished {
        id: "edit".into(),
        name: "edit".into(),
        summary: "updated".into(),
        result: Value::object([]),
    });
    let original = state.rows()[0].clone();
    let text = original
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.starts_with("↳ edit fixture.rs"));
    assert!(!text.contains("old();") && !text.contains("new();"));
    start(&mut state, "next");
    assert_eq!(state.rows()[0], original);
    assert!(matches!(&state.items[0], Item::Tool { change: Some(saved), .. } if **saved == change));
    assert!(state.rows()[1].is_empty());
}

#[test]
fn reused_tool_id_keeps_each_captured_diff_with_its_own_call() {
    let mut state = State::default();
    for (before, after) in [("one\n", "two\n"), ("two\n", "three\n")] {
        state.event(Event::ToolStarted {
            id: "reused".into(),
            name: "edit".into(),
            arguments: Value::object([("path", Value::string("fixture.txt"))]),
        });
        state.event(Event::ToolChanged {
            id: "reused".into(),
            change: crate::file_change::Change::between(Some(before), after).unwrap(),
        });
        state.event(Event::ToolFinished {
            id: "reused".into(),
            name: "edit".into(),
            summary: "updated".into(),
            result: Value::object([]),
        });
    }
    for (item, (before, after)) in state
        .items
        .iter()
        .zip([("one\n", "two\n"), ("two\n", "three\n")])
    {
        let Item::Tool { change, .. } = item else {
            panic!("missing tool")
        };
        assert_eq!(
            change.as_deref(),
            crate::file_change::Change::between(Some(before), after).as_ref()
        );
    }
}

#[test]
fn a_notice_settles_tool_bookkeeping_without_losing_its_pending_result() {
    let mut state = State::default();
    start(&mut state, "first");
    state.message(Kind::Notice, "Saved fixture export.");
    assert!(matches!(
        &state.items[0],
        Item::Tool {
            last: Some(true),
            result: None,
            ..
        }
    ));
    finish(&mut state, "first", "retained result");
    let settled = state.rows();
    start(&mut state, "second");
    state.close_tools();
    assert_eq!(state.rows()[..1], settled);
    assert!(
        matches!(&state.items[0], Item::Tool { result: Some(result), .. }
        if result.get("stdout").and_then(Value::as_str) == Some("retained result"))
    );
}
