use super::Panel;
use crate::{
    ask::{AnswerDraft, Draft, Request},
    json,
    tui::{line::Line, state::State, text, theme::SELECTED_SURFACE, view},
};

fn request(arguments: &str) -> Request {
    Request::parse("call", &json::parse(arguments).unwrap()).unwrap()
}

const SINGLE: &str = r#"{"questions":[{"id":"rows","title":"Rows",
    "question":"Which rows should the CSV include?",
    "context":"The report currently has active filters.","options":[
    {"id":"visible","label":"Visible rows","description":"Keep filters","recommended":true},
    {"id":"all","label":"All rows","description":"Ignore filters"}]}]}"#;

const SEVERAL: &str = r#"{"questions":[
    {"id":"formats","title":"Formats","question":"Which formats?","multiple":true,
     "options":[{"id":"csv","label":"CSV"},{"id":"xlsx","label":"XLSX"}]},
    {"id":"delivery","title":"Delivery","question":"Where should exports go?"}]}"#;

fn dock(request: &Request, panel: &Panel, width: usize, height: usize) -> Vec<Line> {
    let state = State {
        width,
        height,
        question: Some(request.clone()),
        ask_panel: Some(panel.clone()),
        ..State::default()
    };
    view::composer_frame(&state, "fixture", "folder").live
}

fn plain(rows: &[Line]) -> Vec<String> {
    rows.iter()
        .map(|row| row.plain().trim_end().to_owned())
        .collect()
}

#[test]
fn the_cursor_moves_freely_and_only_space_enter_or_typing_select() {
    let request = request(SINGLE);
    let question = &request.questions[0];
    let mut panel = Panel::new(&request, None);
    assert!(panel.move_row(question, false));
    assert!(panel.entry().picked.is_empty());
    assert!(panel.select(question));
    assert_eq!(panel.entry().picked, [1]);
    assert!(panel.type_text(question, "Only my team"));
    let entry = panel.entry();
    assert_eq!((entry.row, entry.other, entry.picked.len()), (2, true, 0));
    assert!(!panel.select(question), "Space is typed in the own words");
    assert!(panel.move_row(question, true));
    assert!(panel.choose(question));
    assert_eq!(
        (panel.entry().picked.clone(), panel.entry().other),
        (vec![1], false)
    );
    panel.entries[0].row = 2;
    panel.entries[0].editor.replace(String::new());
    assert!(!panel.choose(question), "empty own words are no answer");

    let several = self::request(SEVERAL);
    let mut panel = Panel::new(&several, None);
    let formats = &several.questions[0];
    panel.select(formats);
    panel.move_row(formats, false);
    panel.select(formats);
    panel.select(formats);
    assert_eq!(panel.entry().picked, [0]);
    assert_eq!(panel.answers(&several), Err(1));
    panel.switch(&several, true);
    panel.type_text(&several.questions[1], "Email");
    let answers = panel.answers(&several).unwrap();
    assert_eq!(answers[0].choices, ["csv"]);
    assert_eq!(answers[1].text, "Email");
    let restored = Panel::new(&several, Some(&panel.draft(&several)));
    assert_eq!(restored, panel);
}

#[test]
fn multiple_choices_and_text_share_one_answer() {
    let request = request(SEVERAL);
    let mut panel = Panel::new(&request, None);
    let q = &request.questions[0];
    panel.select(q);
    panel.move_row(q, false);
    panel.type_text(q, "Also JSON");
    assert_eq!(panel.entry().answer(q).unwrap().choices, ["csv"]);
    assert_eq!(panel.entry().answer(q).unwrap().text, "Also JSON");
    let rows = plain(&dock(&request, &panel, 44, 12)).join("\n");
    assert!(
        rows.contains("● CSV") && rows.contains("○ XLSX") && rows.contains("Also JSON"),
        "{rows}"
    );
    assert!(!rows.contains("Delivery"));
}

#[test]
fn an_earlier_draft_restores_its_choice_and_words() {
    let request = request(SINGLE);
    let draft = Draft {
        id: "call".into(),
        step: 0,
        answers: vec![AnswerDraft {
            choices: vec!["all".into(), "missing".into()],
            other: false,
            text: "Keep dates".into(),
            caret: 4,
            row: 9,
        }],
    };
    let panel = Panel::new(&request, Some(&draft));
    let entry = panel.entry();
    assert_eq!((entry.picked.clone(), entry.row), (vec![1], 2));
    assert_eq!(
        (entry.editor.text.as_str(), entry.editor.cursor),
        ("Keep dates", 4)
    );
    let other = Draft {
        id: "elsewhere".into(),
        ..draft
    };
    assert_eq!(
        Panel::new(&request, Some(&other)),
        Panel::new(&request, None)
    );
}

#[test]
fn compact_focus_does_not_choose_the_recommendation() {
    let request = request(SINGLE);
    let panel = Panel::new(&request, None);
    for (width, height) in [(44, 12), (100, 29)] {
        let rows = dock(&request, &panel, width, height);
        assert!(rows.iter().all(|r| text::cells(&r.plain()) <= width));
        let focus = rows
            .iter()
            .find(|row| row.plain().starts_with("○ Visible"))
            .unwrap();
        assert!(
            focus
                .spans
                .iter()
                .any(|span| span.background == Some(SELECTED_SURFACE))
        );
        let shown = plain(&rows).join("\n");
        assert!(
            shown.contains("recommended")
                && shown.contains("Enter send")
                && shown.contains("Esc dismiss"),
            "{shown}"
        );
        assert!(!shown.contains("Ctrl+D") && !shown.contains("Other"));
    }
}

#[test]
fn narrow_options_keep_distinguishing_words_and_follow_the_focused_choice() {
    let request = request(
        r#"{"questions":[{"id":"scope","title":"Scope","question":"Where?","options":[
        {"id":"a","label":"Apply all of these changes to staging","description":"Internal users only","recommended":true},
        {"id":"b","label":"Apply all of these changes to production","description":"All customers"}]}]}"#,
    );
    let mut panel = Panel::new(&request, None);
    let rows = dock(&request, &panel, 32, 24);
    let shown = plain(&rows).join("\n");
    assert!(
        shown.contains("staging") && shown.contains("Internal users only"),
        "{shown}"
    );
    assert!(panel.move_row(&request.questions[0], false));
    let rows = dock(&request, &panel, 32, 12);
    assert!(rows.iter().all(|r| text::cells(&r.plain()) <= 32));
    assert!(
        rows.iter().any(|r| r.plain().contains("production")
            && r.spans
                .iter()
                .any(|s| s.background == Some(SELECTED_SURFACE))),
        "{:?}",
        plain(&rows)
    );
    assert!(plain(&rows).join("\n").contains("All customers"));
    assert!(panel.entry().picked.is_empty());
}

#[test]
fn many_questions_and_options_stay_reachable_and_restore() {
    // Twelve questions of twenty options each, past the former four and six.
    let option = |id: usize| format!(r#"{{"id":"o{id}","label":"Option {id}"}}"#);
    let options = (0..20).map(option).collect::<Vec<_>>().join(",");
    let questions = (0..12)
        .map(|id| {
            format!(
                r#"{{"id":"q{id}","title":"Decision {id:02}","question":"Pick one for {id}","options":[{options}]}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let request = request(&format!(r#"{{"questions":[{questions}]}}"#));
    let mut panel = Panel::new(&request, None);
    for _ in 0..11 {
        assert!(panel.switch(&request, true));
    }
    let question = &request.questions[11];
    panel.entries[11].row = usize::MAX;
    let rows = plain(&dock(&request, &panel, 80, 24));
    assert!(
        rows.iter()
            .any(|s| s.contains("Decision 11") && s.contains("12/12")),
        "{rows:?}"
    );
    // The cursor reaches the twentieth option and the window follows it.
    panel.entries[11].row = 0;
    for _ in 0..19 {
        assert!(panel.move_row(question, false));
    }
    assert!(panel.select(question));
    let rows = plain(&dock(&request, &panel, 80, 24));
    assert!(rows.iter().any(|row| row.contains("Option 19")), "{rows:?}");
    assert_eq!(panel.entry().answer(question).unwrap().choices, ["o19"]);

    // The saved draft restores every answer in progress.
    let draft = panel.draft(&request);
    let parsed = Draft::parse(&draft.value()).unwrap();
    assert_eq!(parsed, draft);
    let restored = Panel::new(&request, Some(&parsed));
    assert_eq!(restored.entries[11].picked, [19]);
    assert_eq!(restored.step, 11);
}

#[test]
fn answered_pairs_wrap_at_one_inset_with_a_single_blank_between_them() {
    let args = json::parse(SEVERAL).unwrap();
    let result=json::parse(r#"{"outcome":"answered","answers":[{"id":"formats","choices":["csv"],"text":"plus an archive"},{"id":"delivery","choices":[],"text":"Email the team lead"}]}"#).unwrap();
    let rows = super::transcript(&args, &result, 16);
    let mut gaps = 0;
    let mut answers = 0;
    for row in rows {
        let line = row.plain();
        if line.is_empty() {
            gaps += 1;
            continue;
        }
        assert!(line.starts_with("  ") && text::cells(&line) <= 16, "{line}");
        if row
            .spans
            .iter()
            .any(|span| span.background == Some(crate::tui::theme::USER_SURFACE))
        {
            answers += 1;
            assert_eq!(row.spans[0].background, None);
        }
    }
    assert_eq!(gaps, 1);
    assert!(answers >= 4);
}
