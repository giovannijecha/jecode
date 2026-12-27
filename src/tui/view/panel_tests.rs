use super::composer_frame as frame;
use super::*;
use crate::{
    backend::Model,
    effort::Effort,
    sessions::Summary,
    tui::{
        motion,
        selector::{Purpose, Selector},
        state::Kind,
        theme::{ACCENT, CURSOR, USER_SURFACE},
    },
};

fn model(index: usize) -> Model {
    Model {
        id: format!("fixture/model-{index}"),
        name: format!("Fixture model {index}"),
        prompt_price: None,
        completion_price: None,
        efforts: vec![Effort::Default, Effort::High],
    }
}

fn sessions() -> Vec<Summary> {
    (0..12)
        .map(|index| Summary {
            id: format!("1234-56-{index}"),
            code: format!("K7M2{index:02}"),
            created: 1_794_821_400_000,
            prompts: 2,
            preview: format!("Saved request {index}"),
            title: "Legacy name".into(),
            updated: 0,
            backend: "openrouter".into(),
            model: "fixture/model".into(),
        })
        .collect()
}

mod controls_tests;
mod field_tests;

#[test]
fn every_menu_replaces_the_composer_with_a_titled_sheet_and_its_keys() {
    let models: Vec<_> = (0..12).map(model).collect();
    let mut key = Selector::key("openrouter");
    key.editor.insert("isolated-fixture-key");
    for menu in [
        Selector::settings(
            "fixture/model",
            Effort::High,
            80,
            Default::default(),
            Default::default(),
            Default::default(),
        ),
        Selector::models(&models, false, "fixture/model-1"),
        Selector::efforts(model(1), false, Effort::High),
        Selector::sessions(&sessions(), "1234-56-0"),
        Selector::sessions(&[], ""),
        Selector::copy(&[]),
        Selector::loading("Model", "Loading model catalog…", false),
        key,
    ] {
        let mut state = State {
            selector: Some(menu),
            ..State::default()
        };
        state.editor.insert("kept private draft");
        let draft = state.editor.clone();
        let menu = state.selector.as_ref().unwrap();
        let form = matches!(menu.purpose, Purpose::Key(_));
        let typed = menu.searchable || form;
        let title = menu.title.clone();
        let frame = frame(&state, "fixture/model", "directory");
        let rows: Vec<_> = frame.live.iter().map(Line::plain).collect();
        assert!(
            rows.iter().all(|row| !row.contains("kept private draft")),
            "{rows:#?}"
        );
        let title_row = rows
            .iter()
            .position(|row| row.contains(&title))
            .expect("sheet title");
        let hints = rows
            .iter()
            .position(|row| row.contains("Esc"))
            .expect("close hints");
        assert!(title_row < hints, "{rows:#?}");
        if typed {
            let (field, _) = frame.cursor.expect("editable field");
            assert!(title_row < field && field < hints, "{rows:#?}");
        } else {
            assert_eq!(frame.cursor, None);
        }
        assert!(frame.live.iter().all(|line| {
            line.background.is_none() && !line.plain().contains("isolated-fixture-key")
        }));
        if let Some((row, column)) = frame.cursor {
            let line = &frame.live[row];
            assert!(line.paint(state.width).contains(&CURSOR.to_string()));
            assert!(column < state.width);
        }
        assert_eq!(state.editor, draft);
    }
}

#[test]
fn loading_starts_in_the_composers_cell_and_only_the_label_shimmers() {
    let label = "Loading model catalog…";
    for width in [24, 80] {
        let mut state = State {
            width,
            ..State::default()
        };
        let (row, column) = frame(&state, "model", "dir").cursor.unwrap();
        assert_eq!(column, 0);
        state.selector = Some(Selector::loading("Model", label, false));
        motion::set_frame(0);
        let still = frame(&state, "model", "dir");
        motion::set_frame(8);
        let lit = frame(&state, "model", "dir");
        motion::set_frame(0);
        assert_eq!(lit.cursor, None);
        assert_eq!(lit.live[row].plain(), label);
        assert!(lit.live[row - 1].plain().contains("Model"));
        assert!(lit.live[row + 1].plain().contains("Esc close"));
        assert_ne!(lit.live[row], still.live[row]);
        assert_eq!(lit.live[..row], still.live[..row]);
        assert_eq!(lit.live[row + 1..], still.live[row + 1..]);
    }
}

#[test]
fn loading_keeps_the_escape_hint_when_wrapped_rows_overflow() {
    let state = State {
        width: 24,
        height: 4,
        selector: Some(Selector::loading("Model", &"Loading… ".repeat(12), false)),
        ..State::default()
    };
    let rows = frame(&state, "model", "dir").live;
    assert!(rows[0].plain().contains("Model"));
    assert!(rows[1].plain().starts_with("Loading…"));
    assert!(rows.last().unwrap().plain().contains("Esc close"));
}

#[test]
fn a_two_row_loading_panel_keeps_the_message_and_escape() {
    for (width, hint) in [(3, "Esc"), (7, "Esc"), (9, "Esc close"), (24, "Esc close")] {
        let state = State {
            width,
            height: 2,
            selector: Some(Selector::loading("Model", "Loading model catalog…", false)),
            ..State::default()
        };
        let rows: Vec<_> = frame(&state, "model", "dir")
            .live
            .iter()
            .map(Line::plain)
            .collect();
        assert_eq!(rows.len(), 2);
        assert!(
            rows[0].starts_with(&"Loading"[..width.min(7)]),
            "{width}: {rows:?}"
        );
        assert!(rows[1].contains(hint), "{width}: {rows:?}");
    }
}

#[test]
fn sign_in_link_wraps_without_losing_the_url_or_escape_control() {
    let url = "https://auth.openai.com/oauth/authorize?client_id=fixture&state=long-fixture-state";
    let mut menu = Selector::loading(
        "Continue with ChatGPT",
        &format!("Waiting… Open in browser: {url}"),
        false,
    );
    menu.parent = Some("OpenAI");
    for width in [44, 80] {
        let state = State {
            width,
            height: 30,
            selector: Some(Selector::loading(
                "Continue with ChatGPT",
                &menu.message,
                false,
            )),
            ..State::default()
        };
        let rows = frame(&state, "fixture/model", "directory").live;
        let text: String = rows
            .iter()
            .map(|line| line.plain())
            .collect::<Vec<_>>()
            .join("");
        let compact: String = text
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        assert!(text.contains("auth.openai.com"));
        assert!(compact.contains("long-fixture-state"));
        assert!(text.contains("Esc"));
    }
}

#[test]
fn slash_arguments_keep_the_panel_and_escape_restores_the_draft_and_caret() {
    let mut state = State::default();
    state.editor.insert("/resume ABC123");
    state.suggestions.refresh(&state.editor.text);
    assert!(state.suggestions.panel);
    assert!(!state.suggestions.visible);
    let draft = state.editor.clone();
    let commands = frame(&state, "fixture/model", "directory");
    let rows: Vec<_> = commands.live.iter().map(Line::plain).collect();
    assert!(
        commands
            .live
            .iter()
            .all(|line| line.background != Some(USER_SURFACE))
    );
    let (row, column) = commands.cursor.unwrap();
    assert_eq!(column, text::cells(&draft.text));
    assert_eq!(rows[row].trim_end(), draft.text);
    assert!(
        rows[..row]
            .iter()
            .any(|line| line.contains("Resume or delete")),
        "{rows:#?}"
    );
    assert!(!rows.iter().any(|row| row.contains("No matching command")));
    state.suggestions.dismiss();
    let normal = frame(&state, "fixture/model", "directory");
    let rows: Vec<_> = normal.live.iter().map(Line::plain).collect();
    assert!(!rows.iter().any(|row| row.starts_with("─ Commands")));
    assert!(rows.iter().any(|row| row.starts_with('─')));
    assert_eq!(state.editor, draft);
    assert_eq!(normal.cursor.unwrap().1, column);
    state.suggestions.refresh(&state.editor.text);
    assert!(state.suggestions.panel);
}

#[test]
fn resume_does_not_describe_unsent_text_as_a_request() {
    let mut saved = sessions();
    saved.truncate(1);
    saved[0].prompts = 0;
    saved[0].preview = "Unsent draft".into();
    let state = State {
        selector: Some(Selector::sessions(&saved, "")),
        width: 80,
        height: 24,
        ..State::default()
    };
    let rows = frame(&state, "fixture/model", "directory").live;
    assert!(rows.iter().any(|row| row.plain().contains("Unsent draft")));
    assert!(
        rows.iter()
            .all(|row| !row.plain().contains("First request:"))
    );
}

#[test]
fn resume_shows_the_filtered_request_on_its_code_row_without_details() {
    let mut menu = Selector::sessions(&sessions(), "1234-56-0");
    menu.editor.insert("K7M21");
    menu.refresh();
    menu.move_selection(false);
    let mut state = State {
        selector: Some(menu),
        height: 32,
        ..State::default()
    };
    for columns in [14, 24, 44, 80] {
        state.width = columns;
        let lines = frame(&state, "fixture/model", "directory").live;
        let rows: Vec<_> = lines.iter().map(Line::plain).collect();
        assert!(
            rows.iter()
                .all(|line| text::cells(line) <= columns && !line.contains("Legacy name"))
        );
        assert!(
            rows.iter().any(|line| line.starts_with("#K7M211")),
            "{rows:?}"
        );
        if columns >= 44 {
            let row = rows
                .iter()
                .find(|line| line.starts_with("#K7M211"))
                .unwrap();
            assert!(row.contains("Saved request 11"));
            assert!(
                rows.iter()
                    .all(|line| !line.contains("Started ") && !line.contains("First request:"))
            );
        }
    }
}

#[test]
fn searchable_menus_keep_the_title_and_count_separate_from_the_query() {
    let mut menu = Selector::sessions(&sessions(), "1234-56-0");
    menu.editor.insert("Saved request");
    menu.refresh();
    let state = State {
        selector: Some(menu),
        ..State::default()
    };
    let frame = frame(&state, "fixture/model", "directory");
    let title = frame
        .live
        .iter()
        .find(|line| line.plain().contains("Resume · current folder"))
        .unwrap();
    assert!(title.plain().contains("12 conversations"));
    assert!(!title.plain().contains("Saved request"));
    let (row, _) = frame.cursor.unwrap();
    assert!(frame.live[row].plain().contains("Saved request"));
    assert!(!frame.live[row].plain().contains("12 conversations"));
}

#[test]
fn settings_feedback_stays_visible_above_the_panel_in_a_short_window() {
    let mut state = State {
        height: 8,
        selector: Some(Selector::settings(
            "fixture/model",
            Effort::High,
            80,
            Default::default(),
            Default::default(),
            Default::default(),
        )),
        notice: Some(crate::tui::Feedback::result(
            Kind::Error,
            "Could not save settings",
        )),
        ..State::default()
    };
    let original = state.selector.as_ref().unwrap().selected;
    let frame = frame(&state, "fixture/model", "directory");
    let rows: Vec<_> = frame.live.iter().map(Line::plain).collect();
    assert!(rows.len() <= state.height);
    assert!(
        rows.iter()
            .any(|row| row.contains("Could not save settings")),
        "{rows:#?}"
    );
    assert!(frame.cursor.is_some());
    assert_eq!(state.selector.as_ref().unwrap().selected, original);
    state.height = 24;
    assert!(
        super::frame(&state, "fixture/model", "directory")
            .live
            .iter()
            .any(|line| line.plain().contains("Providers"))
    );
}

#[test]
fn model_options_show_only_technical_ids_and_mark_current() {
    let models: Vec<_> = [
        ("fixture/a", "Short description"),
        ("fixture/a-longer-identifier", "Long description"),
        ("fixture/b", "Middle description"),
    ]
    .into_iter()
    .map(|(id, name)| Model {
        id: id.into(),
        name: name.into(),
        ..model(0)
    })
    .collect();
    let mut state = State {
        width: 80,
        height: 30,
        ..State::default()
    };
    state.selector = Some(Selector::models(&models, false, "fixture/b"));
    let live = frame(&state, "fixture/model", "directory").live;
    let rows: Vec<_> = live.iter().map(Line::plain).collect();
    let options: Vec<_> = rows
        .iter()
        .filter(|row| row.starts_with("fixture/"))
        .collect();
    assert_eq!(options.len(), 3, "{rows:#?}");
    assert!(
        options
            .iter()
            .all(|row| row.starts_with("fixture/") && !row.contains("description"))
    );
    assert!(options[2].contains("fixture/b") && options[2].trim_end().ends_with("current"));
    let current = live
        .iter()
        .find(|line| line.plain().contains("fixture/b"))
        .unwrap();
    assert!(current.spans.iter().any(|span| {
        span.text == "current" && span.style == ACCENT && span.background.is_some()
    }));
    assert!(
        !rows
            .iter()
            .any(|row| row.contains('✓') || row.contains('●'))
    );

    // Too narrow for both: names stay whole and descriptions give way.
    state.width = 40;
    let rows: Vec<_> = frame(&state, "fixture/model", "directory")
        .live
        .iter()
        .map(Line::plain)
        .collect();
    assert!(
        rows.iter()
            .any(|row| row.contains("fixture/a-longer-identifier")),
        "{rows:#?}"
    );
    assert!(rows.iter().all(|row| !row.contains("Short")), "{rows:#?}");
}
