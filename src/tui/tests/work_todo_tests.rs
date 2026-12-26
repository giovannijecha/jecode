use super::*;
use crate::{
    events::Event,
    todo::{Plan, Task},
    tui::{keys::Decoded, line::Line, terminal::Key},
};

mod updates;

fn key(code: u16) -> Key {
    Key {
        code,
        modifiers: 0,
        character: 0,
    }
}

/// A set call's arguments; each task is `(id, status)` titled `Task <id>`.
fn set(title: &str, tasks: &[(&str, &str)]) -> Value {
    Value::object([
        ("action", Value::string("set")),
        ("title", Value::string(title)),
        (
            "tasks",
            Value::Array(
                tasks
                    .iter()
                    .map(|(id, status)| {
                        Value::object([
                            ("id", Value::string(*id)),
                            ("title", Value::string(format!("Task {id}"))),
                            ("status", Value::string(*status)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn get() -> Value {
    Value::object([("action", Value::string("get"))])
}

/// Runs a todo_list call through the transcript as the agent would answer it.
fn call(state: &mut State, plan: &mut Option<Plan>, id: &str, arguments: Value) {
    state.event(Event::ToolStarted {
        id: id.into(),
        name: "todo_list".into(),
        arguments: arguments.clone(),
    });
    let result = if arguments.get("action").and_then(Value::as_str) == Some("set") {
        match Plan::set(&arguments, plan.as_ref()) {
            Ok(next) => {
                *plan = Some(next.clone());
                next.value()
            }
            Err(error) => Value::object([("error", Value::string(&error))]),
        }
    } else {
        plan.clone().unwrap_or_else(Plan::empty).value()
    };
    state.event(Event::ToolFinished {
        id: id.into(),
        name: "todo_list".into(),
        summary: crate::events::tool_summary("todo_list", &result),
        result,
    });
}

fn todo_rows(state: &State) -> Vec<String> {
    state
        .rows()
        .into_iter()
        .zip(&state.items)
        .filter(|(_, item)| matches!(item, state::Item::Tool { name, .. } if name == "todo_list"))
        .map(|(rows, _)| {
            let rows = rows.iter().map(Line::plain).filter(|row| !row.is_empty());
            rows.collect::<Vec<_>>().join("\n")
        })
        .collect()
}

#[test]
fn only_the_call_creating_a_plan_has_a_conversation_row() {
    let mut state = State::default();
    let mut plan = None;
    call(&mut state, &mut plan, "read-none", get());
    let open = [("t1", "in_progress"), ("t2", "pending"), ("t3", "pending")];
    call(&mut state, &mut plan, "create", set("CSV export", &open));
    call(&mut state, &mut plan, "read", get());
    let step = [("t1", "done"), ("t2", "in_progress"), ("t3", "pending")];
    call(&mut state, &mut plan, "step", set("CSV export", &step));
    let replan = [("t1", "done"), ("t2", "in_progress"), ("t3", "cancelled")];
    call(
        &mut state,
        &mut plan,
        "replan",
        set("CSV export via menu", &replan),
    );
    call(
        &mut state,
        &mut plan,
        "invalid",
        set("CSV export", &[("t1", "bad")]),
    );
    let end = [("t1", "done"), ("t2", "done"), ("t3", "cancelled")];
    call(
        &mut state,
        &mut plan,
        "end",
        set("CSV export via menu", &end),
    );
    call(&mut state, &mut plan, "after-end", get());
    let next = [("n1", "pending"), ("n2", "pending")];
    call(&mut state, &mut plan, "next", set("Release notes", &next));
    let rows = todo_rows(&state);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].matches("todo_list set").count(), 2);
    assert!(rows[1].is_empty());
    assert_eq!(plan.unwrap().revision, 5);
    state.width = 24;
    let trace = &todo_rows(&state)[0];
    assert!(
        trace.starts_with("↳ ") && crate::tui::text::cells(trace) <= 24,
        "{trace}"
    );
}

#[test]
fn a_failed_creating_call_keeps_its_row_and_the_next_set_creates_again() {
    let mut state = State::default();
    let mut plan = None;
    call(
        &mut state,
        &mut plan,
        "bad",
        set("Export", &[("t1", "unknown")]),
    );
    call(
        &mut state,
        &mut plan,
        "good",
        set("Export", &[("t1", "pending")]),
    );
    let rows = todo_rows(&state);
    assert_eq!(rows.len(), 2);
    assert!(
        rows[0].contains("todo_list set") && rows[0].contains("error"),
        "{rows:?}"
    );
    assert!(rows[1].is_empty());
}

#[test]
fn hidden_calls_do_not_split_traces() {
    let mut state = State::default();
    let mut plan = None;
    call(
        &mut state,
        &mut plan,
        "create",
        set("Map", &[("t1", "pending")]),
    );
    state.begin_tool_turn();
    for (id, path) in [("r1", "a.rs"), ("r2", "b.rs")] {
        state.event(Event::ToolStarted {
            id: id.into(),
            name: "read".into(),
            arguments: Value::object([("path", Value::string(path))]),
        });
        state.event(Event::ToolFinished {
            id: id.into(),
            name: "read".into(),
            summary: "1 line".into(),
            result: Value::object([("content", Value::string("fn main() {}"))]),
        });
        call(&mut state, &mut plan, &format!("{id}-step"), get());
    }
    state.finish_tool_turn();
    assert_eq!(state.items.len(), 3);
    let trace = state.rows()[1..].concat();
    assert!(trace[1].plain().starts_with("↳ read a.rs"));
    assert!(trace[1].plain().contains("read b.rs"));

    state.begin_tool_turn();
    call(&mut state, &mut plan, "done", set("Map", &[("t1", "done")]));
    call(&mut state, &mut plan, "read", get());
    state.finish_tool_turn();
    assert_eq!(state.items.len(), 3);
    assert_eq!(state.rows()[1..].concat(), trace);
}

#[test]
fn creating_rows_and_the_latest_plan_survive_resume() {
    let directory = Directory::new();
    let home = Directory::new();
    let open = set("CSV export", &[("t1", "in_progress"), ("t2", "pending")]);
    let step = set("CSV export", &[("t1", "done"), ("t2", "in_progress")]);
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call("todo-1", "todo_list", open),
                    tool_call("todo-2", "todo_list", get()),
                ],
            ),
        ),
        (
            200,
            completion("", vec![tool_call("todo-3", "todo_list", step)]),
        ),
        (200, completion("Export planned.", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    let mut app = App::new(agent, config(&directory), None);
    submit(&mut app, "Add CSV export");
    finish(&mut app);
    assert!(todo_rows(&app.state)[0].starts_with("↳ todo_list set"));
    assert_eq!(app.state.todo_plan.as_ref().unwrap().revision, 2);
    let id = app.persistence.as_ref().unwrap().id();
    drop(app);
    assert_eq!(fixture.finish().len(), 3);

    let next = HttpFixture::new(vec![]);
    let mut agent = Agent::new(
        OpenRouter::fixture(next.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    let mut resumed = App::new(agent, config(&directory), None);
    resumed.resume_session(&id);
    assert!(todo_rows(&resumed.state)[0].starts_with("↳ todo_list set"));
    let plan = resumed.state.todo_plan.as_ref().unwrap();
    assert_eq!((plan.revision, plan.tasks[0].status.as_str()), (2, "done"));
    // A later set on the open plan adds no row after resume either.
    let mut plan = Some(plan.clone());
    let replan = set("CSV export", &[("t1", "done"), ("t2", "done")]);
    call(&mut resumed.state, &mut plan, "todo-4", replan);
    assert_eq!(todo_rows(&resumed.state).len(), 1);
    assert!(next.finish().is_empty());
}

fn long_plan() -> Plan {
    let status = |index: usize| match index {
        0..4 => "done",
        4 | 5 => "in_progress",
        _ => "pending",
    };
    Plan {
        title: "Session storage migration".into(),
        revision: 3,
        tasks: (0..14)
            .map(|index| Task {
                id: format!("t{index}"),
                title: format!("Task {index}"),
                status: status(index).into(),
                note: String::new(),
                agent: None,
            })
            .collect(),
    }
}

fn delegated_plan() -> (Plan, Vec<Value>) {
    let task = |id: &str, title: &str, status: &str, agent: Option<&str>| Task {
        id: id.into(),
        title: title.into(),
        status: status.into(),
        note: "for the model".into(),
        agent: agent.map(Into::into),
    };
    let plan = Plan {
        title: "CSV export".into(),
        revision: 4,
        tasks: vec![
            task("t1", "Inspect the report", "done", None),
            task("t2", "Write the exporter", "in_progress", None),
            task("t3", "Cover edge cases", "in_progress", Some("a1")),
            task("t4", "Benchmark large files", "pending", Some("a2")),
            task("t5", "Ask about encoding", "waiting", None),
            task("t6", "Support XML", "cancelled", None),
            task("t7", "Update the docs", "pending", None),
        ],
    };
    let record = |id: &str, number: usize, state: &str| {
        Value::object([
            ("id", Value::string(id)),
            ("number", Value::number(number)),
            ("state", Value::string(state)),
        ])
    };
    let records = vec![record("a1", 1, "returned"), record("a2", 2, "failed")];
    (plan, records)
}

#[test]
fn current_plan_count_and_notes_survive_filtering() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let (plan, records) = delegated_plan();
    app.state.todo_plan = Some(plan);
    app.state.collaboration = records;
    app.state.width = 44;
    app.state.height = 12;
    app.state.editor.insert("saved draft");
    app.open_todo();
    let dock = |app: &App| {
        view::composer_frame(&app.state, "fixture", "folder")
            .live
            .iter()
            .map(Line::plain)
            .collect::<Vec<_>>()
            .join("\n")
    };
    app.input(Decoded::Paste("edge".into())).unwrap();
    let shown = dock(&app);
    assert!(
        shown.contains("1/6 done") && shown.contains("review"),
        "{shown}"
    );
    assert!(!shown.contains("Write the exporter") && !shown.contains("for the model"));
    app.input(Decoded::Key(key(13))).unwrap();
    assert!(dock(&app).contains("for the model"));
    app.input(Decoded::Key(key(27))).unwrap();
    assert!(!dock(&app).contains("for the model"));
    app.input(Decoded::Text("missing".into())).unwrap();
    assert!(dock(&app).contains("No matches"));
    app.input(Decoded::Key(key(27))).unwrap();
    assert_eq!(app.state.editor.text, "saved draft");
    assert!(fixture.finish().is_empty());
}

#[test]
fn notes_follow_the_selected_task_in_a_scrolled_list() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let mut plan = long_plan();
    plan.tasks[4].note = "Current progress".into();
    plan.tasks[5].status = "blocked".into();
    plan.tasks[5].note = "Missing input".into();
    app.state.todo_plan = Some(plan);
    app.state.height = 24;
    app.open_todo();
    for (input, index) in [(Decoded::Key(key(13)), 4), (Decoded::Scroll(1), 5)] {
        app.input(input).unwrap();
        let tasks = &app.state.todo_plan.as_ref().unwrap().tasks;
        let dock = view::composer_frame(&app.state, "fixture", "folder").live;
        let at = dock
            .iter()
            .position(|row| row.plain().contains(&tasks[index].title))
            .unwrap();
        assert!(dock[at].plain().ends_with(['│', '┃']));
        assert_eq!(dock[at + 1].plain().trim(), tasks[index].note);
        assert!(dock[at + 2].plain().contains(&tasks[index + 1].title));
    }
    assert!(fixture.finish().is_empty());
}

#[test]
fn paging_past_the_last_note_keeps_its_final_page_open() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let mut plan = long_plan();
    plan.tasks.truncate(1);
    plan.tasks[0].note = "First line\n".repeat(16) + "Final line";
    app.state.todo_plan = Some(plan);
    app.state.height = 12;
    app.open_todo();
    app.input(Decoded::Key(key(13))).unwrap();
    let last_page = |app: &App| {
        view::composer_frame(&app.state, "fixture", "folder")
            .live
            .iter()
            .any(|line| line.plain().contains("Final line"))
    };
    for _ in 0..17 {
        if last_page(&app) {
            break;
        }
        app.input(Decoded::Key(key(34))).unwrap();
    }
    assert!(last_page(&app));
    app.input(Decoded::Key(key(34))).unwrap();
    assert!(last_page(&app));
    app.input(Decoded::Key(key(33))).unwrap();
    assert!(!last_page(&app));
    assert!(fixture.finish().is_empty());
}

#[test]
fn the_menu_opens_on_the_first_unfinished_task_and_pages_by_visible_rows() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    app.state.todo_plan = Some(long_plan());
    app.state.height = 12;
    app.open_todo();
    let selected = |app: &App| app.state.todo_panel.as_ref().unwrap().selected;
    assert_eq!(selected(&app), 4);
    let (_, room) = view::todo_dimensions(&app.state);
    app.input(Decoded::Key(key(34))).unwrap();
    assert_eq!(selected(&app), 4 + room);
    app.input(Decoded::Key(key(36))).unwrap();
    assert_eq!(selected(&app), 0);
    assert!(fixture.finish().is_empty());
}
