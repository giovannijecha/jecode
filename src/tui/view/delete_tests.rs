use super::*;
use crate::{
    sessions::Summary,
    tui::{
        selector::{Purpose, Selector},
        state::Kind,
        theme::BAD,
    },
};

fn sessions() -> Vec<Summary> {
    (0..10)
        .map(|index| Summary {
            id: format!("1234-56-{index}"),
            code: format!("K7M2{index:02}"),
            created: 1_794_821_400_000,
            prompts: 2,
            preview: format!("Saved request {index}"),
            title: "Legacy name".into(),
            updated: index,
            backend: "openrouter".into(),
            model: "fixture/model".into(),
        })
        .collect()
}

#[test]
fn resume_marks_deletion_in_the_existing_list_and_keeps_confirmation_visible_in_small_viewports() {
    let entries = sessions();
    let mut state = State::default();
    state.editor.insert("kept draft");
    let mut menu = Selector::sessions(&entries, &entries[3].id);
    menu.selected = 3;
    menu.toggle_delete();
    state.selector = Some(menu);
    let full = frame(&state, "fixture/model", "fixture directory");
    let rendered = full
        .live
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("─ Resume · current folder"));
    // The marked row keeps its place and names the pending deletion.
    let marked = full
        .live
        .iter()
        .find(|line| line.plain().starts_with("#K7M203"))
        .unwrap();
    let name = marked
        .spans
        .iter()
        .find(|span| span.text.contains("#K7M203"));
    assert_eq!(name.unwrap().style, BAD.bold());
    // The question in BAD replaces the keys, with its own keys as text.
    let confirmation = |frame: &Frame| {
        frame
            .live
            .iter()
            .find(|line| line.plain().contains("Del"))
            .cloned()
    };
    let question = confirmation(&full).unwrap();
    assert!(
        question
            .plain()
            .contains("Delete conversation and files, stop processes?")
    );
    assert!(question.spans.iter().any(|span| span.style == BAD));
    assert!(rendered.contains("Enter delete") && rendered.contains("Esc cancel"));
    assert!(!rendered.contains("↑↓ move"));
    let marked = |line: &Line| {
        line.plain().starts_with('#')
            && focused(line)
            && line.spans.iter().any(|span| span.style == BAD.bold())
    };
    assert!(full.live.iter().any(marked));
    for width in [8, 18, 40, 80] {
        for height in [1, 2, 4, 6, 10, 20] {
            state.width = width;
            state.height = height;
            let fitted = frame(&state, "fixture/model", "fixture directory");
            assert!(fitted.live.len() <= height);
            assert!(
                fitted
                    .live
                    .iter()
                    .all(|line| text::cells(&line.plain()) <= width)
            );
            let rows: Vec<_> = fitted.live.iter().map(Line::plain).collect();
            assert!(fitted.cursor.is_some(), "{width}x{height} {rows:?}");
            if height >= 4 {
                assert!(confirmation(&fitted).is_some(), "{width}x{height} {rows:?}");
            }
            if width >= 18 && height >= 6 {
                assert!(fitted.live.iter().any(marked), "{width}x{height} {rows:?}");
            }
            assert_eq!(state.editor.text, "kept draft");
        }
    }
}

#[test]
fn resume_exposes_delete_control_and_shows_errors_but_not_receipts_over_the_list() {
    let entries = sessions();
    let mut state = State {
        selector: Some(Selector::sessions(&entries, &entries[3].id)),
        ..State::default()
    };
    let rendered = frame(&state, "fixture/model", "fixture")
        .live
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains(" Ctrl+D delete"));
    state.height = 8;
    state.selector.as_mut().unwrap().toggle_delete();
    if let Purpose::Sessions { working, .. } = &mut state.selector.as_mut().unwrap().purpose {
        *working = true;
    }
    let busy = frame(&state, "fixture/model", "fixture")
        .live
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(busy.matches("Deleting conversation…").count(), 1);
    assert!(!busy.contains(" Enter delete"));
    assert!(busy.contains(" Ctrl+Q quit after cleanup"));
    state.selector = Some(Selector::sessions(&entries, &entries[3].id));
    for (kind, message) in [
        (Kind::Error, "Session is already open"),
        (Kind::Notice, "Deleted #K7M203"),
    ] {
        state.notice = Some(crate::tui::Feedback::result(kind, message));
        let rendered = frame(&state, "fixture/model", "fixture")
            .live
            .iter()
            .map(Line::plain)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            rendered.contains(message),
            matches!(kind, Kind::Error),
            "{rendered}"
        );
        assert!(state.selector.is_some());
    }
}
