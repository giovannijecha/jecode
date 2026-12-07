use super::*;
use crate::{
    agent::Agent,
    backend::openrouter::OpenRouter,
    json::Value,
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
    tui::{Decoded, selector::Purpose, terminal::Key, tests, text, theme, view},
};

mod timing;

fn app(directory: &Directory, endpoint: &str) -> App {
    let config = tests::config(directory);
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent
        .enable_sessions(config.store.path().parent().unwrap())
        .unwrap();
    App::new(agent, config, None)
}

fn press(app: &mut App, code: u16, modifiers: u8) {
    assert!(
        !app.input(Decoded::Key(Key {
            code,
            modifiers,
            character: 0
        }))
        .unwrap()
    );
}

fn type_text(app: &mut App, text: &str) {
    assert!(!app.input(Decoded::Text(text.into())).unwrap());
}

fn submit(app: &mut App, text: &str) {
    assert!(app.state.editor.prompt().is_empty());
    type_text(app, text);
    press(app, 13, 0);
}

fn render(app: &mut App) -> String {
    app.renderer
        .update(&app.state, "fixture/model", "project", Instant::now())
}

fn paint(app: &mut App) -> String {
    let output = render(app);
    assert!(confirmation_drawn(&mut app.state, || None).is_none());
    output
}

fn screen(app: &App) -> String {
    view::composer_frame(&app.state, "fixture/model", "project")
        .live
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

fn goal_call(id: &str, action: &str, extra: &[(&str, &str)]) -> Value {
    completion(
        "",
        vec![tool_call(
            id,
            "goal",
            Value::entries(
                [("action", Value::string(action))].into_iter().chain(
                    extra
                        .iter()
                        .map(|(key, value)| (*key, Value::string(*value))),
                ),
            ),
        )],
    )
}

#[test]
fn goal_inspection_from_commands_keeps_draft_attachments_and_caret() {
    let directory = Directory::new();
    let mut app = app(&directory, "http://127.0.0.1:1/chat/completions");
    submit(&mut app, "/goal");
    assert!(screen(&app).contains("No goal in this conversation"));
    press(&mut app, 27, 0);
    submit(&mut app, "/goal Save the working export");
    assert!(screen(&app).contains("Goal started"));
    assert!(app.worker.is_none(), "the poll loop owns the only worker");
    submit(&mut app, "/goal pause");
    app.state.editor.insert("keep this draft");
    let pool = app.persistence.as_ref().unwrap().store().attachments();
    let attachment = pool
        .import_bytes("fixture.png", &crate::attachments::tests::png(2, 2))
        .unwrap();
    app.state.editor.attach(attachment);
    app.state.editor.cursor = 4;
    let draft = app.state.editor.clone();
    press(&mut app, 71, 4);
    type_text(&mut app, "goal");
    press(&mut app, 13, 0);
    assert!(app.state.goal_sheet.is_some());
    let visible = screen(&app);
    assert!(
        visible.contains("draft kept") && visible.contains("State     Paused"),
        "{visible}"
    );
    assert!(
        view::composer_frame(&app.state, "fixture/model", "project")
            .cursor
            .is_none()
    );
    type_text(&mut app, "1");
    press(&mut app, 27, 0);
    assert!(matches!(
        app.state.selector.as_ref().unwrap().purpose,
        Purpose::Commands { .. }
    ));
    press(&mut app, 27, 0);
    assert_eq!(app.state.editor, draft);
    assert!(app.worker.is_none());
}

#[test]
fn goal_replacement_has_no_default_and_escape_restores_the_original_command() {
    let directory = Directory::new();
    let mut app = app(&directory, "http://127.0.0.1:1/chat/completions");
    submit(&mut app, "/goal Verify the Windows archive");
    submit(&mut app, "/goal pause");
    let command = "/goal Verify the Linux archive  ";
    submit(&mut app, command);
    paint(&mut app);
    press(&mut app, 13, 0);
    app.input(Decoded::Paste("1".into())).unwrap();
    assert_eq!(app.state.goal_confirmation.as_ref().unwrap().focus, None);
    for light in [false, true] {
        theme::set_light(light);
        let frame = view::frame(&app.state, "fixture/model", "project");
        let vt =
            crate::tui::render::Renderer::new().paint(&frame, app.state.width, app.state.height);
        assert!(vt.contains(&format!("\x1b[{}m\x1b[49mWindows", theme::MUTED.strike())));
        assert!(vt.contains(&format!("\x1b[{}m\x1b[49mLinux", theme::STRONG.bold())));
    }
    theme::set_light(false);
    press(&mut app, 27, 0);
    assert_eq!(app.state.editor.text, command);
    assert_eq!(app.state.editor.cursor, command.len());
    press(&mut app, 13, 0);
    paint(&mut app);
    type_text(&mut app, "2");
    assert_eq!(
        app.goal_observer.current().unwrap().objective,
        "Verify the Windows archive"
    );
    submit(&mut app, command);
    paint(&mut app);
    press(&mut app, 40, 0);
    assert_eq!(app.state.goal_confirmation.as_ref().unwrap().focus, Some(0));
    assert!(screen(&app).contains("Enter choose"));
    press(&mut app, 13, 0);
    let goal = app.goal_observer.current().unwrap();
    assert_eq!(goal.objective, "Verify the Linux archive");
    assert_eq!(goal.status, Status::Paused);
    assert!(app.state.editor.text.is_empty());
}

#[test]
fn goal_proposal_arrival_protects_typing_and_escape_returns_closed_in_the_same_turn() {
    let fixture = HttpFixture::new(vec![
        (
            200,
            goal_call(
                "proposal",
                "propose",
                &[
                    ("objective", "Verify the Linux archive"),
                    ("reason", "CI also runs Linux"),
                ],
            ),
        ),
        (200, completion("Kept the current objective.", vec![])),
    ]);
    let directory = Directory::new();
    let mut app = app(&directory, &fixture.endpoint);
    submit(&mut app, "/goal Verify the Windows archive");
    submit(&mut app, "/goal pause");
    submit(&mut app, "Compare the two archive checks");
    type_text(&mut app, "Follow-up ");
    press(&mut app, 71, 4);
    type_text(&mut app, "goal");
    press(&mut app, 13, 0);
    assert!(app.state.goal_sheet.is_some());
    tests::wait_until(&mut app, |app| app.state.goal_confirmation.is_some());
    assert!(app.state.goal_sheet.is_none());
    let visible = screen(&app);
    assert!(
        visible.contains("Waiting for you")
            && visible.contains("from the model")
            && visible.contains("CI also runs Linux"),
        "{visible}"
    );
    paint(&mut app);
    app.state.goal_confirmation.as_mut().unwrap().guard =
        Guard::arrive(Some(Instant::now()), Instant::now());
    type_text(&mut app, "1");
    press(&mut app, 8, 0);
    press(&mut app, 13, 0);
    assert!(app.state.goal_confirmation.is_some());
    assert_eq!(app.state.editor.text, "Follow-up ");
    press(&mut app, 27, 0);
    assert!(app.state.goal_confirmation.is_none() && app.state.selector.is_none());
    assert_eq!(app.state.editor.text, "Follow-up ");
    tests::finish(&mut app);
    assert_eq!(
        app.goal_observer.current().unwrap().objective,
        "Verify the Windows archive"
    );
    let requests = fixture.finish();
    assert!(requests[1].body.encode().contains("closed"));
    assert!(!requests[1].body.encode().contains("declined"));
    assert!(
        app.state
            .rows()
            .into_iter()
            .flatten()
            .flat_map(|line| line.spans)
            .any(|span| span.text.contains("GOAL") && span.background == Some(theme::BADGE_COORD))
    );
}

#[test]
fn goal_resume_during_ask_does_not_replace_its_worker_or_waiting_status() {
    let question = tool_call("ask-fixture", "ask_user", crate::json::parse(r#"{"questions":[{"id":"scope","title":"Scope","question":"Which archive?","options":[{"id":"local","label":"Local"},{"id":"remote","label":"Remote"}]}]}"#).unwrap());
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![question])),
        (200, completion("Question answered.", vec![])),
        (
            200,
            goal_call("done", "completed", &[("reason", "Archive verified")]),
        ),
    ]);
    let directory = Directory::new();
    let mut app = app(&directory, &fixture.endpoint);
    submit(&mut app, "/goal Verify the archive");
    submit(&mut app, "/goal pause");
    submit(&mut app, "Which archive should we check?");
    tests::wait_until(&mut app, |app| app.state.ask_panel.is_some());
    press(&mut app, 27, 0); // Keep the Ask while the composer takes keys.
    submit(&mut app, "/goal resume");
    let status = screen(&app);
    assert!(
        status.contains("Waiting for you")
            && status.contains("/ask answer")
            && status.contains("Goal active"),
        "{status}"
    );
    assert!(app.worker.is_some());
    assert!(!app.start_goal_continuation());
    submit(&mut app, "/ask");
    press(&mut app, 13, 0);
    tests::wait_until(&mut app, |app| {
        app.state
            .goal
            .as_ref()
            .is_some_and(|goal| goal.status == Status::Completed)
            && app.worker.is_none()
    });
    assert_eq!(fixture.finish().len(), 3);
    submit(&mut app, "/goal resume");
    assert!(screen(&app).contains("Goal is complete"));
    submit(&mut app, "/goal Verify both archives");
    paint(&mut app);
    type_text(&mut app, "1");
    let goal = app.goal_observer.current().unwrap();
    assert_eq!(goal.status, Status::Paused);
    assert!(
        !goal
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Archive verified"))
    );
}

#[test]
fn queued_user_message_precedes_an_eligible_goal() {
    let fixture = HttpFixture::new(vec![(200, goal_call("done", "completed", &[]))]);
    let directory = Directory::new();
    let mut app = app(&directory, &fixture.endpoint);
    submit(&mut app, "/goal Verify outputs");
    app.state
        .queue
        .push("Use the user-selected fixture")
        .unwrap();
    app.poll().unwrap();
    tests::finish(&mut app);
    assert_eq!(
        tests::task_content(&fixture.finish()[0]),
        "Use the user-selected fixture"
    );
    assert_eq!(
        app.goal_observer.current().unwrap().status,
        Status::Completed
    );
}

#[test]
fn escape_pauses_only_a_stopped_turn_while_clear_leaves_it_running() {
    for clear in [false, true] {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let fixture = HttpFixture::streaming_with_wait(vec![Response::GatedStream {
            head: "data: {\"choices\":[{\"delta\":{\"content\":\"A fixture is running\"},\"finish_reason\":null}]}\n\n".into(),
            tail: "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
            release: held,
        }], std::time::Duration::from_secs(5));
        let directory = Directory::new();
        let mut app = app(&directory, &fixture.endpoint);
        submit(&mut app, "/goal Verify outputs");
        submit(&mut app, "Start this ordinary turn first");
        tests::wait_until(&mut app, |app| {
            app.state
                .items
                .iter()
                .any(|item| matches!(item, crate::tui::state::Item::Streaming { .. }))
        });
        submit(&mut app, "/goal");
        press(&mut app, 27, 0);
        assert_eq!(
            app.goal_observer.current().unwrap().status,
            Status::Active,
            "closing inspection is not a stop"
        );
        if clear {
            submit(&mut app, "/goal clear");
            assert!(app.goal_observer.current().is_none());
            assert!(!app.state.activity.as_ref().unwrap().stopping);
        } else {
            press(&mut app, 27, 0);
            assert!(app.state.activity.as_ref().unwrap().stopping);
            let goal = app.goal_observer.current().unwrap();
            assert_eq!(goal.status, Status::Paused);
            assert_eq!(goal.detail.as_deref(), Some("stopped with Esc"));
        }
        let _ = release.send(());
        tests::finish(&mut app);
        assert_eq!(fixture.finish().len(), 1);
    }
}

#[test]
fn long_goal_comparison_opens_on_proposed_and_pages_back_without_cutting_wide_words() {
    let directory = Directory::new();
    let mut app = app(&directory, "http://127.0.0.1:1/chat/completions");
    app.state.width = 44;
    let path = format!("path/{}", "雪".repeat(60));
    let raw = format!("Keep the importer checks {path} ");
    let current = format!("{raw}{}", "for every saved fixture ".repeat(12));
    let proposed = format!("{raw}with the extra points");
    submit(&mut app, &format!("/goal {current}"));
    submit(&mut app, "/goal pause");
    submit(&mut app, &format!("/goal {proposed}"));
    let visible = screen(&app);
    assert!(
        visible.contains("Proposed")
            && visible.contains("PgUp/PgDn +")
            && visible.contains("Keep current")
            && visible.contains("Esc back"),
        "{visible}"
    );
    assert!(
        !visible.contains("Current") && !visible.contains('…'),
        "{visible}"
    );
    assert!(
        visible.lines().all(|row| text::cells(row) <= 44),
        "{visible}"
    );
    while view::goal_window(&app.state).unwrap().start > 0 {
        press(&mut app, 33, 0);
    }
    assert!(screen(&app).contains("Current"));
}

#[test]
fn goal_word_marks_fold_punctuation_and_do_not_decorate_rewrites() {
    let (a, b) = words::comparison(
        "Keep the  Windows archive.\nHere",
        "Keep the  Linux archive,\nHere",
    );
    assert_eq!(a.plain(), "Keep the  Windows archive.\nHere");
    assert_eq!(b.plain(), "Keep the  Linux archive,\nHere");
    assert_eq!(
        a.spans
            .iter()
            .filter(|span| span.style == theme::MUTED.strike())
            .map(|span| span.text.as_str())
            .collect::<Vec<_>>(),
        ["Windows"]
    );
    assert_eq!(
        b.spans
            .iter()
            .filter(|span| span.style == theme::STRONG.bold())
            .map(|span| span.text.as_str())
            .collect::<Vec<_>>(),
        ["Linux"]
    );
    let (a, b) = words::comparison("One unrelated objective", "A completely different proposal");
    assert!(a.spans.iter().all(|span| span.style == theme::MUTED));
    assert!(b.spans.iter().all(|span| span.style == theme::BODY));
}
