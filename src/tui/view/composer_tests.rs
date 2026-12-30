use super::{composer_frame as frame, *};
use crate::{
    events::Event,
    tui::{
        activity::Activity,
        selector::Selector,
        terminal::Key,
        theme::{CURSOR, DIM, HAIRLINE},
    },
};

#[test]
fn turn_phases_stay_distinct_without_a_status_glyph() {
    let mut state = State {
        activity: Some(Activity::new()),
        ..State::default()
    };
    for (event, label) in [
        (Event::Preparing, "Preparing request"),
        (
            Event::Waiting {
                model: "fixture".into(),
            },
            "Waiting for model",
        ),
        (Event::Reasoning, "Thinking"),
        (Event::Working, "Working"),
    ] {
        state.event(event);
        let line = frame(&state, "model", "dir").live[0].plain();
        assert!(line.starts_with(label), "{line}");
        assert!(line.ends_with("Esc interrupt"));
    }
    state.activity.as_mut().unwrap().stopping = true;
    assert!(
        frame(&state, "model", "dir").live[0]
            .plain()
            .starts_with("Stopping")
    );
}
#[test]
fn idle_composer_uses_the_arrow_prefix_and_exactly_two_hairlines() {
    let mut state = State::default();
    for value in ["", "draft"] {
        state.editor.insert(value);
        let f = frame(&state, "model", "dir");
        assert_eq!(f.cursor, Some((1, 2 + value.len())));
        assert_eq!(f.live.len(), 4);
        for index in [0, 2] {
            let rule = &f.live[index];
            assert_eq!(rule.plain(), "─".repeat(state.width));
            assert!(rule.spans.iter().all(|s| s.style == HAIRLINE));
        }
        assert_eq!(f.live[1].spans[0].text, "→ ");
        assert!(f.live[1].plain().starts_with(if value.is_empty() {
            "→ Write a message"
        } else {
            "→ draft"
        }));
    }
}

#[test]
fn composer_wrapping_and_arrow_align_with_sent_requests() {
    let mut state = State {
        width: 24,
        ..State::default()
    };
    let text = "align this wrapped prompt with sent text";
    state.editor.insert(text);
    state.message(crate::tui::state::Kind::User, text);
    let draft = frame(&state, "model", "dir");
    let sent: Vec<String> = state.rows()[0].iter().map(Line::plain).collect();
    let composer_rows: Vec<String> = draft.live[1..1 + sent.len()]
        .iter()
        .map(|line| line.plain().trim_end().to_owned())
        .collect();
    let sent_trimmed: Vec<String> = sent.iter().map(|row| row.trim_end().to_owned()).collect();
    assert_eq!(composer_rows, sent_trimmed);
    assert!(composer_rows[0].starts_with("→ "));
    assert!(composer_rows[1].starts_with("  "));
}

#[test]
fn ideographic_variation_keeps_the_next_character_and_caret_on_the_draft_row() {
    let left = Key {
        code: 37,
        modifiers: 0,
        character: 0,
    };
    for width in [44, 80] {
        let prefix = "p".repeat(width - 7);
        for glyph in ["葛", "葛\u{e0100}"] {
            let mut state = State {
                width,
                ..State::default()
            };
            let draft = format!("{prefix}{glyph}Z");
            assert!(state.editor.insert(&draft));
            assert!(state.editor.key(left));
            let f = frame(&state, "model", "dir");
            let (row, column) = f.cursor.unwrap();
            assert_eq!(f.live[row].plain(), format!("→ {draft}"));
            assert_eq!(column, width - 3);
            let caret = f.live[row].spans.last().unwrap();
            assert_eq!((caret.text.as_str(), caret.style), ("Z", CURSOR));

            assert!(state.editor.key(left));
            assert_eq!(state.editor.cursor, prefix.len());
            let f = frame(&state, "model", "dir");
            let (row, column) = f.cursor.unwrap();
            assert_eq!(column, width - 5);
            assert!(
                f.live[row]
                    .spans
                    .iter()
                    .any(|span| { span.text == glyph && span.style == CURSOR })
            );
            assert_eq!(state.editor.text, draft);
        }
    }
}

#[test]
fn empty_composer_hint_sweeps_once_without_moving_the_caret() {
    for width in [5, 10, 80] {
        let mut state = State {
            width,
            ..State::default()
        };
        let inset = if width >= 7 { 2 } else { 0 };
        let input = |state: &State| {
            let f = frame(state, "model", "dir");
            let (row, column) = f.cursor.unwrap();
            assert_eq!(column, inset);
            let line = &f.live[row];
            let caret_span = if inset > 0 {
                assert_eq!(line.spans[0].text, "→ ");
                &line.spans[1]
            } else {
                &line.spans[0]
            };
            assert_eq!(caret_span.style, CURSOR);
            line.clone()
        };
        let still = input(&state);
        assert!(state.advance_write_hint(100));
        assert_eq!(input(&state), still);
        assert!(state.advance_write_hint(105));
        let lit = input(&state);
        assert_eq!(lit.plain(), still.plain());
        assert_ne!(lit, still);
        assert!(state.write_hint.moving());
        assert!(!state.advance_write_hint(105));
        // The last visible cell (including an ellipsis) gets the trailing highlight.
        let end = 100 + (text::cells(&still.plain()) - inset) + 6;
        assert!(state.advance_write_hint(end - 1));
        assert_ne!(input(&state), still);
        assert!(state.advance_write_hint(end));
        assert_eq!(input(&state), still);
        assert!(!state.write_hint.moving());
        state.width = 80;
        assert!(!state.advance_write_hint(end + 1));
        assert!(!state.advance_write_hint(200));
    }
}

#[test]
fn the_write_hint_stops_for_drafts_turns_and_panels() {
    let mut state = State::default();
    assert!(state.advance_write_hint(0));
    state.editor.insert("draft");
    assert!(state.advance_write_hint(5));
    assert!(!state.write_hint.moving());
    assert!(
        frame(&state, "model", "dir").live[1]
            .plain()
            .starts_with("→ draft")
    );

    state.editor = Default::default();
    assert!(state.advance_write_hint(6));
    state.activity = Some(Activity::new());
    assert!(state.advance_write_hint(7));
    assert!(!state.write_hint.moving());
    let f = frame(&state, "model", "dir");
    let queue = &f.live[f.cursor.unwrap().0];
    assert_eq!(queue.plain(), "→ Queue a message");
    assert!(queue.spans[2..].iter().all(|span| span.style == DIM));

    state.activity = None;
    assert!(state.advance_write_hint(8));
    state.selector = Some(Selector::loading("Model", "Loading…"));
    assert!(state.advance_write_hint(9));
    assert!(!state.write_hint.moving());
    assert!(!state.advance_write_hint(100));
    state.selector = None;
    assert!(state.advance_write_hint(101));
    assert!(state.write_hint.moving());
}

#[test]
fn multiline_drafts_keep_the_visible_caret_and_range_after_resize() {
    let mut s = State::default();
    s.editor.insert(
        &(1..=12)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    for cursor in [s.editor.text.len(), 25, 0] {
        s.editor.cursor = cursor;
        let original = s.editor.clone();
        for height in [24, 12, 4, 1, 24] {
            s.height = height;
            let f = frame(&s, "model", "dir");
            let (r, c) = f.cursor.unwrap();
            assert!(c < s.width);
            assert!(f.live[r].paint(s.width).contains(&CURSOR.to_string()));
            assert!(f.live.len() <= height);
            assert_eq!(s.editor, original);
            if height == 24 {
                assert!(f.live[0].plain().contains("/ 12"));
            }
        }
    }
}
#[test]
fn queue_and_paused_input_use_the_upper_rule() {
    let mut state = State::default();
    state.queue.push("draft").unwrap();
    let rows = frame(&state, "model", "dir").live;
    assert!(rows[0].plain().contains("Queued · draft"));
    assert!(rows[0].plain().contains("↑ edit"));
    state.activity = Some(Activity::new());
    let rows = frame(&state, "model", "dir").live;
    assert!(rows[1].plain().contains("Ctrl+T steer"));
    assert!(state.queue.steer());
    let rows = frame(&state, "model", "dir").live;
    assert!(rows[1].plain().contains("Steering · draft"));
    assert!(!rows[1].plain().contains("Ctrl+T steer"));
    state.activity = None;
    state.editor.insert("second");
    state.queue.pause();
    let rows = frame(&state, "model", "dir").live;
    assert!(rows[0].plain().contains("Paused · draft"));
    assert!(!rows[0].plain().contains("↑ edit"));
    assert!(rows[1].plain().starts_with("→ second"));
}
#[test]
fn command_list_is_above_the_filter_and_the_hidden_draft_stays_private() {
    let mut s = State::default();
    s.editor.insert("private draft");
    s.selector = Some(Selector::commands(|_| false));
    for width in [44, 80, 100] {
        s.width = width;
        for height in [12, 18, 29] {
            s.height = height;
            let f = frame(&s, "model", "dir");
            let (r, c) = f.cursor.unwrap();
            assert_eq!(c, 0);
            assert!(f.live[..r].iter().any(focused));
            assert!(
                f.live[r + 1..]
                    .iter()
                    .any(|line| line.plain().contains("Esc"))
            );
            assert!(
                !f.live
                    .iter()
                    .any(|line| line.plain().contains("private draft"))
            );
            assert_eq!(s.editor.text, "private draft");
        }
    }
}
