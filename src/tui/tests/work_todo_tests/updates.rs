use super::*;
use crate::tui::{
    text,
    theme::{DIM, WARNING},
};

fn session(directory: &Directory, home: &Directory, fixture: &HttpFixture) -> App {
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    App::new(agent, config(directory), None)
}

#[test]
fn a_partial_update_restores_the_full_snapshot_without_a_second_card() {
    let open = set("CSV export", &[("t1", "done"), ("t2", "pending")]);
    let patch = json::parse(
        r#"{"action":"update","tasks":[
        {"id":"t2","status":"blocked","note":"Missing CSV fixture"}
    ]}"#,
    )
    .unwrap();
    assert!(!State::default().todo_calls.creates(&patch));
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion("", vec![tool_call("create", "todo_list", open)]),
        ),
        (
            200,
            completion("", vec![tool_call("block", "todo_list", patch)]),
        ),
        (200, completion("I need the CSV fixture.", vec![])),
    ]);
    let (directory, home) = (Directory::new(), Directory::new());
    let mut app = session(&directory, &home, &fixture);
    submit(&mut app, "Verify CSV export");
    finish(&mut app);
    let check = |app: &mut App| {
        assert_eq!(todo_rows(&app.state), ["  TODO   CSV export  2 tasks"]);
        app.open_todo();
        let plan = app.state.todo_plan.as_ref().unwrap();
        assert_eq!((plan.title.as_str(), plan.revision), ("CSV export", 2));
        assert_eq!(plan.tasks.len(), 2);
        assert_eq!(plan.tasks[0].status, "done");
        assert_eq!(plan.tasks[1].title, "Task t2");
        assert_eq!(plan.tasks[1].status, "blocked");
        assert_eq!(plan.tasks[1].note, "Missing CSV fixture");
        let frame = view::composer_frame(&app.state, "fixture", "folder");
        assert!(frame.live.iter().any(|row| {
            row.plain().contains("1 of 2 done")
                && row
                    .spans
                    .iter()
                    .any(|s| s.text.contains('▰') && s.style == WARNING)
        }));
        assert!(
            frame
                .live
                .iter()
                .any(|row| row.plain().trim() == "Missing CSV fixture")
        );
    };
    check(&mut app);
    let id = app.persistence.as_ref().unwrap().id();
    drop(app);
    assert_eq!(fixture.finish().len(), 3);
    let offline = HttpFixture::new(vec![]);
    let mut resumed = session(&directory, &home, &offline);
    resumed.resume_session(&id);
    check(&mut resumed);
    assert!(offline.finish().is_empty());
}

#[test]
fn a_finished_step_updates_the_sheet_before_the_batch_enters_history() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.open_todo();
    let mut plan = None;
    call(
        &mut app.state,
        &mut plan,
        "batch_s1",
        set("Build", &[("a", "pending")]),
    );
    let patch =
        json::parse(r#"{"action":"update","tasks":[{"id":"a","status":"waiting"}]}"#).unwrap();
    let updated = plan.unwrap().update(&patch).unwrap();
    app.state.event(Event::ToolStarted {
        id: "batch_s2".into(),
        name: "todo_list".into(),
        arguments: patch,
    });
    app.state.event(Event::ToolFinished {
        id: "batch_s2".into(),
        name: "todo_list".into(),
        summary: String::new(),
        result: updated.value(),
    });
    // The following step is still running, so there is no combined receipt.
    assert!(app.refresh_todo());
    assert!(!app.refresh_todo(), "no redraw for an unchanged plan");
    assert_eq!(app.state.todo_plan.as_ref(), Some(&updated));
    assert_eq!(todo_rows(&app.state).len(), 1);
    let frame = view::composer_frame(&app.state, "fixture", "folder");
    assert!(frame.live.iter().any(|row| row.plain().contains("waiting")));
    assert!(fixture.finish().is_empty());
}

#[test]
fn only_blockers_show_reasons_and_the_last_wrapped_line_is_reachable() {
    let (mut plan, records) = delegated_plan();
    let task = plan.tasks.last_mut().unwrap();
    task.status = "blocked".into();
    task.note = format!("{}\nMissing fixture", "Too few samples. ".repeat(45));
    for columns in [40, 64, 80, 120] {
        let rows = view::todo::rows(&plan, &records, columns);
        let blocked = &rows[6];
        assert!(
            blocked
                .spans
                .iter()
                .any(|s| s.text.contains('○') && s.style == WARNING.bold())
        );
        assert!(
            blocked
                .spans
                .iter()
                .any(|s| s.text == "blocked" && s.style == WARNING)
        );
        assert!(
            rows.iter().all(|row| text::cells(&row.plain()) <= columns
                && !row.plain().contains("for the model"))
        );
        let last = rows.last().unwrap();
        assert_eq!(last.plain().trim(), "Missing fixture");
        assert_eq!(
            last.plain().find("Missing"),
            Some(if columns < 64 { 4 } else { 8 })
        );
        assert!(last.spans.iter().all(|s| s.style == DIM));
    }
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.state.width = 40;
    app.state.height = 16;
    app.open_todo();
    app.state.todo_plan = Some(plan);
    app.state.collaboration = records;
    let visible = |app: &App| {
        view::composer_frame(&app.state, "fixture", "folder")
            .live
            .iter()
            .any(|row| row.plain().contains("Missing fixture"))
    };
    assert!(!visible(&app));
    app.input(Decoded::Key(key(35))).unwrap();
    assert!(visible(&app));
    app.input(Decoded::Key(key(36))).unwrap();
    assert!(!visible(&app));
    assert!(fixture.finish().is_empty());
}
