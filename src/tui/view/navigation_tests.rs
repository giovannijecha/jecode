use super::*;
use crate::{
    backend::Model,
    effort::Effort,
    tui::{selector::Selector, theme::CURSOR},
};

fn draft() -> State {
    let mut state = State::default();
    state
        .editor
        .insert("one\ntwo\nthree\nfour\nfive\nsix\nseven");
    state
}

fn sheet_title(frame: &Frame) -> String {
    let (row, _) = frame.cursor.unwrap();
    frame.live[..row]
        .iter()
        .rev()
        .map(Line::plain)
        .find(|row| row.starts_with("─ "))
        .expect("a title rule above the field")
}

#[test]
fn composer_position_tracks_the_caret_and_wrapping_without_changing_the_draft() {
    let mut state = draft();
    // Fifteen rows give the draft its smallest window, five rows.
    state.height = 15;
    let original = state.editor.text.clone();
    // Edge-anchored scroll: stays stable inside the visible window, scrolls only past an edge.
    for (cursor, range, first) in [
        (0, "1–5 / 7", "→ one"),
        ("one\ntwo\nthree\nfo".len(), "1–5 / 7", "→ one"),
        ("one\ntwo\nthree\nfour\nfive\nsi".len(), "2–6 / 7", "  two"),
        (original.len(), "3–7 / 7", "  three"),
        ("one\ntwo\nthree\nfo".len(), "3–7 / 7", "  three"),
        ("one\ntw".len(), "2–6 / 7", "  two"),
    ] {
        state.editor.cursor = cursor;
        let frame = composer_frame(&state, "model", "directory");
        assert!(frame.live[0].plain().contains(range));
        assert_eq!(frame.live[1].plain().trim_end(), first);
        let (row, column) = frame.cursor.unwrap();
        assert!((1..=5).contains(&row));
        assert!(column < state.width);
        assert!(
            frame.live[row]
                .paint(state.width)
                .contains(&CURSOR.to_string())
        );
        assert_eq!(state.editor.text, original);
    }
    state.editor.replace("x".repeat(10));
    state.width = 10;
    // Two rules, two wrapped rows (6 + 4 cells) and two footer rows.
    assert_eq!(composer_frame(&state, "model", "dir").live.len(), 6);
    state.width = 80;
    let wide = composer_frame(&state, "model", "dir");
    assert_eq!(wide.live[0].plain(), "─".repeat(80));
    assert_eq!(state.editor.text, "x".repeat(10));
}

#[test]
fn short_composers_keep_a_continuous_window_and_an_accurate_range() {
    let mut state = draft();
    state.height = 6;
    let frame = composer_frame(&state, "model", "directory");
    assert_eq!(frame.live.len(), 6);
    assert!(frame.live[0].plain().contains("5–7 / 7"));
    assert_eq!(frame.live[1].plain(), "  five");
    assert_eq!(frame.live[2].plain(), "  six");
    assert_eq!(frame.live[3].plain(), "  seven ");
}

#[test]
fn selector_counts_and_focus_follow_navigation_filtering_and_empty_results() {
    let models: Vec<_> = (0..12)
        .map(|index| Model {
            id: format!("fixture/model-{index}"),
            name: format!("Model {index}"),
            prompt_price: None,
            completion_price: None,
            efforts: vec![Effort::Default],
        })
        .collect();
    let mut state = State {
        selector: Some(Selector::models(&models, "")),
        ..State::default()
    };
    for selected in [0, 9, 11] {
        state.selector.as_mut().unwrap().selected = selected;
        let frame = composer_frame(&state, "model", "directory");
        assert!(sheet_title(&frame).contains("12 models"));
        let focus = format!("fixture/model-{selected} ");
        assert!(
            frame
                .live
                .iter()
                .any(|row| super::focused(row) && row.plain().contains(&focus))
        );
        assert_eq!(frame.live.iter().filter(|line| focused(line)).count(), 1);
    }
    let menu = state.selector.as_mut().unwrap();
    menu.editor.insert("model-10");
    menu.refresh();
    let filtered = composer_frame(&state, "model", "directory");
    assert!(sheet_title(&filtered).contains("1 of 12 models"));
    assert!(
        filtered
            .live
            .iter()
            .any(|row| row.plain().contains("fixture/model-10"))
    );
    let menu = state.selector.as_mut().unwrap();
    menu.editor.replace("no-such-model".into());
    menu.refresh();
    let empty = composer_frame(&state, "model", "directory");
    assert!(
        empty
            .live
            .iter()
            .any(|row| row.plain().contains("No matching option"))
    );
    assert!(sheet_title(&empty).contains("0 of 12 models"));
}

#[test]
fn narrow_queued_input_keeps_the_caret_and_original_message() {
    let mut s = State::default();
    s.queue.push("queued request").unwrap();
    for width in [4, 12, 24, 44, 80] {
        s.width = width;
        for height in [2, 6, 12] {
            s.height = height;
            let f = composer_frame(&s, "model", "directory");
            assert!(f.cursor.is_some());
            assert!(f.live.len() <= height);
            assert!(f.live.iter().all(|l| text::cells(&l.plain()) <= width));
            assert_eq!(s.queue.pending().unwrap().0, "queued request");
        }
    }
}
#[test]
fn completion_uses_one_continuous_list_above_the_actual_draft() {
    let mut s = State::default();
    s.editor.insert("/");
    s.suggestions.refresh("/");
    let f = composer_frame(&s, "model", "directory");
    let (r, c) = f.cursor.unwrap();
    assert_eq!(c, 3);
    assert!(f.live[r].plain().starts_with("→ /"));
    assert!(sheet_title(&f).contains("Commands"));
    assert!(
        f.live[..r]
            .iter()
            .any(|l| focused(l) && l.plain().starts_with('/'))
    );
    assert!(f.live[..r].iter().all(|l| !l.plain().starts_with('›')));
}
#[test]
fn single_counts_read_singular_and_narrow_rows_keep_the_model_before_a_chip() {
    let models = vec![Model {
        id: "fixture/only".into(),
        name: "Only".into(),
        prompt_price: None,
        completion_price: None,
        efforts: vec![Effort::Default],
    }];
    let mut state = State {
        selector: Some(Selector::models(&models, "fixture/only")),
        ..State::default()
    };
    let frame = composer_frame(&state, "model", "directory");
    let rows: Vec<_> = frame.live.iter().map(Line::plain).collect();
    assert!(
        rows.iter().any(|row| row.ends_with("1 model ─")),
        "{rows:#?}"
    );
    assert!(
        frame
            .live
            .iter()
            .any(|line| line.plain().contains(" current "))
    );
    state.width = 8;
    let narrow = composer_frame(&state, "model", "directory");
    let focused = narrow.live.iter().find(|line| focused(line)).unwrap();
    assert!(
        focused.plain().ends_with("only  ") || focused.plain().trim_end().ends_with("only"),
        "{}",
        focused.plain()
    );
    assert!(!focused.plain().contains("current"));
}

#[test]
fn the_placeholder_shortens_with_an_ellipsis_inside_the_input_width() {
    let state = State {
        width: 12,
        ..State::default()
    };
    let frame = composer_frame(&state, "model", "directory");
    let (row, _) = frame.cursor.unwrap();
    assert_eq!(frame.live[row].plain(), "→ Write a…");
    assert!(
        frame
            .live
            .iter()
            .all(|line| text::cells(&line.plain()) <= 12)
    );
}
