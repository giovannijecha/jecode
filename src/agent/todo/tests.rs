use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture, stored_tool_call},
    tools::Tools,
};

fn agent(directory: &Directory) -> Agent {
    let fixture = HttpFixture::new(vec![]);
    Agent::new(
        OpenRouter::fixture(fixture.endpoint),
        Tools::new(directory.path()).unwrap(),
    )
}

fn set_call(id: &str, title: &str, status: &str) -> crate::backend::ToolCall {
    let arguments = Value::object([
        ("action", Value::string("set")),
        ("title", Value::string(title)),
        (
            "tasks",
            Value::Array(vec![Value::object([
                ("id", Value::string("t1")),
                ("title", Value::string("Inspect")),
                ("status", Value::string(status)),
            ])]),
        ),
    ]);
    crate::backend::ToolCall {
        id: id.into(),
        name: "todo_list".into(),
        arguments: arguments.encode(),
    }
}

fn record(agent: &mut Agent, call: &crate::backend::ToolCall) -> Value {
    agent.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("assistant")),
        (
            "tool_calls",
            Value::Array(vec![stored_tool_call(
                &call.id,
                &call.name,
                crate::json::parse(&call.arguments).unwrap(),
            )]),
        ),
    ]));
    let result = agent.execute_tool(call);
    agent.tool_result(call, &result);
    result
}

#[test]
fn set_get_and_invalid_update_use_original_tool_history() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    let first = record(&mut agent, &set_call("one", "Export", "pending"));
    assert_eq!(first.get("revision").and_then(Value::as_usize), Some(1));
    let failed = record(&mut agent, &set_call("bad", "Export", "unknown"));
    assert!(failed.get("error").is_some());
    assert_eq!(agent.todo_plan().unwrap().revision, 1);
    let next = record(&mut agent, &set_call("two", "Export", "done"));
    assert_eq!(next.get("revision").and_then(Value::as_usize), Some(2));
    assert_eq!(agent.todo_plan().unwrap().tasks[0].status, "done");
    assert!(agent.request_environment().contains("revision 2"));
    let get = agent
        .todo_tool(&Value::object([("action", Value::string("get"))]))
        .unwrap();
    assert_eq!(get, next);
    let history = agent.messages.lock().unwrap();
    assert_eq!(
        crate::json::parse(history[2].get("content").unwrap().as_str().unwrap()).unwrap(),
        first
    );
}

#[test]
fn separate_agents_keep_separate_plans() {
    let parent_directory = Directory::new();
    let child_directory = Directory::new();
    let mut parent = agent(&parent_directory);
    let mut child = agent(&child_directory);
    child.child = true;
    record(&mut child, &set_call("child", "Inspect API", "done"));
    assert!(parent.todo_plan().is_none());
    record(&mut parent, &set_call("parent", "Ship feature", "pending"));
    assert_eq!(child.todo_plan().unwrap().title, "Inspect API");
    assert_eq!(parent.todo_plan().unwrap().title, "Ship feature");
}

#[test]
fn visible_plan_receipt_supplies_the_task_list() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    let plan = record(&mut agent, &set_call("plan", "Export report", "pending"));
    let request = agent.transport_messages();
    let receipt = request
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .unwrap();
    assert_eq!(
        receipt.get("content").and_then(Value::as_str),
        Some(plan.encode().as_str())
    );
    let state = request.last().unwrap().get("content").unwrap();
    let state = state.as_str().unwrap();
    assert!(state.contains("revision 1"));
    assert!(!state.contains("Export report"));
    assert!(!state.contains("t1 [pending] Inspect"));

    let end = agent.messages.lock().unwrap().len();
    agent.context.returned.extend(1..end);
    let request = agent.transport_messages();
    assert!(
        request
            .iter()
            .all(|message| message.get("role").and_then(Value::as_str) != Some("tool"))
    );
    let state = request.last().unwrap().get("content").unwrap();
    let state = state.as_str().unwrap();
    assert!(state.contains("Export report"));
    assert!(state.contains("t1 [pending] Inspect"));
}

#[test]
fn saved_plan_survives_resume_and_context_projection() {
    let directory = Directory::new();
    let home = Directory::new();
    let mut first = agent(&directory);
    first.enable_sessions(home.path()).unwrap();
    let id = first.sessions().unwrap().id();
    first.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Build the export flow")),
    ]));
    record(&mut first, &set_call("saved", "Build export", "pending"));
    let change = crate::backend::ToolCall {
        id: "updated".into(), name: "todo_list".into(),
        arguments: r#"{"action":"update","tasks":[{"id":"t1","status":"blocked","note":"Need export format"}]}"#.into(),
    };
    record(&mut first, &change);
    first.context.from = first.messages.lock().unwrap().len();
    first.context.summary = "Earlier implementation compressed".into();
    first.save_session().unwrap();
    drop(first);
    let mut resumed = agent(&directory);
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    let plan = resumed.todo_plan().unwrap();
    assert_eq!(plan.revision, 2);
    assert_eq!(plan.tasks[0].status, "blocked");
    assert!(
        resumed
            .request_environment()
            .contains("t1 [blocked] Inspect — Need export format")
    );
    assert!(!resumed.can_continue_processes());
    assert!(!resumed.can_continue_collaboration());
    assert!(resumed.request_environment().contains("Build export"));
    let projected = resumed.transport_messages();
    assert!(
        projected
            .last()
            .unwrap()
            .get("content")
            .and_then(Value::as_str)
            .unwrap()
            .contains("revision 2")
    );
    assert!(
        !projected
            .iter()
            .any(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
    );
    let old_id = resumed.sessions().unwrap().id();
    resumed
        .start_new(resumed.model().into(), resumed.effort())
        .unwrap();
    assert!(resumed.todo_plan().is_none());
    resumed.resume(&old_id).unwrap();
    assert_eq!(resumed.todo_plan().unwrap(), plan);
}

#[test]
fn a_plan_past_the_former_caps_is_set_saved_and_resumed() {
    // 150 tasks with long titles and notes: past the former 40 tasks,
    // 200/800-byte fields and the 32 KiB snapshot.
    let directory = Directory::new();
    let home = Directory::new();
    let mut first = agent(&directory);
    first.enable_sessions(home.path()).unwrap();
    let id = first.sessions().unwrap().id();
    first.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Plan the migration")),
    ]));
    let tasks = (0..150)
        .map(|index| {
            Value::object([
                ("id", Value::string(format!("task-{index}"))),
                (
                    "title",
                    Value::string(format!("Step {index} {}", "t".repeat(400))),
                ),
                ("status", Value::string("pending")),
                ("note", Value::string("n".repeat(2000))),
            ])
        })
        .collect();
    let call = crate::backend::ToolCall {
        id: "large".into(),
        name: "todo_list".into(),
        arguments: Value::object([
            ("action", Value::string("set")),
            ("title", Value::string("p".repeat(1000))),
            ("tasks", Value::Array(tasks)),
        ])
        .encode(),
    };
    let result = record(&mut first, &call);
    assert!(result.get("error").is_none(), "{}", result.encode());
    assert!(result.encode().len() > 32 * 1024);
    let plan = first.todo_plan().unwrap();
    assert_eq!(plan.tasks.len(), 150);
    // The request can use its complete receipt for a visible plan.
    let environment = first.request_environment();
    assert!(environment.contains("action=get for the full plan"));
    assert!(!environment.contains("Step 0"));
    first.save_session().unwrap();
    drop(first);
    let mut resumed = agent(&directory);
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert_eq!(resumed.todo_plan().unwrap(), plan);
}

#[test]
fn a_long_id_cannot_hide_blockers_or_active_work_after_compaction() {
    let project = Directory::new();
    let mut agent = agent(&project);
    let long_id = "a".repeat(5000);
    let call = crate::backend::ToolCall {
        id: "plan".into(),
        name: "todo_list".into(),
        arguments: format!(
            r#"{{"action":"set","title":"Ship","tasks":[
            {{"id":"first","title":"Inspect","status":"done"}},
            {{"id":"work","title":"Build","status":"in_progress"}},
            {{"id":"{long_id}","title":"Verify","status":"blocked","note":"Missing fixture"}}
        ]}}"#
        ),
    };
    record(&mut agent, &call);
    agent.context.from = agent.messages.lock().unwrap().len();
    let state = agent.request_environment();
    let blocked = state.find("[blocked] Verify — Missing fixture").unwrap();
    let active = state.find("work [in_progress] Build").unwrap();
    assert!(blocked < active && active < state.find("first [done]").unwrap());
    assert_eq!(agent.todo_plan().unwrap().tasks[2].id, long_id);
}

#[test]
fn invalid_updates_publish_nothing_even_after_valid_patches() {
    let project = Directory::new();
    let mut agent = agent(&project);
    let update = |tasks: &str| crate::backend::ToolCall {
        id: "patch".into(),
        name: "todo_list".into(),
        arguments: format!(r#"{{"action":"update","tasks":{tasks}}}"#),
    };
    let valid = update(r#"[{"id":"t1","status":"in_progress"}]"#);
    assert!(record(&mut agent, &valid).get("error").is_some());
    let original = record(&mut agent, &set_call("start", "Export", "pending"));
    for input in [
        "[]",
        "null",
        r#"[{"id":"t1"}]"#,
        r#"[{"id":"t1","bad":true}]"#,
        r#"[{"id":"t1","title":""}]"#,
        r#"[{"id":"t1","status":"unknown"}]"#,
        r#"[{"id":"t1","note":null}]"#,
        r#"[{"id":"t1","agent":null}]"#,
        r#"[{"id":"t1","note":"two\nlines"}]"#,
        r#"[{"id":"t1","agent":42}]"#,
        r#"[{"id":"t1","status":"blocked","note":"  "}]"#,
        r#"[{"id":"t1","status":"done"},{"id":"missing","status":"blocked"}]"#,
        r#"[{"id":"t1","status":"done"},{"id":"t1","title":"Twice"}]"#,
    ] {
        assert!(
            record(&mut agent, &update(input)).get("error").is_some(),
            "{input}"
        );
        assert_eq!(agent.todo_plan().unwrap().value(), original);
    }
    let result = record(&mut agent, &valid);
    assert_eq!(result.get("revision"), Some(&Value::number(2)));
    assert_eq!(agent.todo_plan().unwrap().value(), result);
}
