use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    mode::Mode,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::fs;

fn agent(project: &Directory, fixture: &HttpFixture) -> Agent {
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Full).unwrap();
    agent
}

fn fixture(calls: Vec<Value>) -> HttpFixture {
    HttpFixture::new(vec![
        (200, completion("", calls)),
        (200, completion("Done", vec![])),
    ])
}

fn write(path: &str, policy: &str) -> Value {
    tool_call(
        path,
        "write",
        Value::object([
            ("path", Value::string(path)),
            ("content", Value::string("written")),
            ("execution", Value::string(policy)),
        ]),
    )
}

fn read(path: &str) -> Value {
    tool_call(path, "read", Value::object([("path", Value::string(path))]))
}

fn results(agent: &Agent) -> Vec<Value> {
    agent
        .messages
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|m| json::parse(m.get("content").unwrap().as_str().unwrap()).unwrap())
        .collect()
}

fn skipped(result: &Value) {
    assert_eq!(
        result.get("outcome").and_then(Value::as_str),
        Some("not_executed"),
        "{result:?}"
    );
}

#[test]
fn a_group_includes_every_wave_and_the_singleton_tail() {
    for declared in [false, true] {
        for failed in [Some(0), Some(4), Some(8), None] {
            let dir = Directory::new();
            let mut calls = Vec::new();
            for i in 0..9 {
                let path = format!("f{i}");
                if declared {
                    if Some(i) == failed {
                        fs::create_dir(dir.path().join(&path)).unwrap();
                    }
                    calls.push(write(&path, "parallel"));
                } else {
                    if Some(i) != failed {
                        fs::write(dir.path().join(&path), "read").unwrap();
                    }
                    calls.push(read(&path));
                }
            }
            calls.extend([
                write("after", "after_success"),
                write("next", "after_success"),
                write("independent", "serial"),
                write("fresh", "after_success"),
            ]);
            let fx = fixture(calls);
            let mut a = agent(&dir, &fx);
            a.run_turn("Run", &mut |_| Ok(())).unwrap();
            let receipts = results(&a);
            assert_eq!(receipts.len(), 13);
            for (i, result) in receipts[..9].iter().enumerate() {
                assert_eq!(
                    result.get("error").is_some(),
                    Some(i) == failed,
                    "{result:?}"
                );
            }
            for path in ["after", "next"] {
                assert_eq!(dir.path().join(path).is_file(), failed.is_none());
            }
            if failed.is_some() {
                skipped(&receipts[9]);
                skipped(&receipts[10]);
            }
            for path in ["independent", "fresh"] {
                assert!(dir.path().join(path).is_file());
            }
            assert_eq!(fx.finish().len(), 2);
        }
    }
}

#[test]
fn no_dependency_crosses_a_model_response() {
    let dir = Directory::new();
    let fx = HttpFixture::new(vec![
        (200, completion("", vec![write("first", "serial")])),
        (
            200,
            completion(
                "",
                vec![write("orphan", "after_success"), write("last", "serial")],
            ),
        ),
        (200, completion("done", vec![])),
    ]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Run", &mut |_| Ok(())).unwrap();
    skipped(&results(&a)[1]);
    assert!(!dir.path().join("orphan").exists());
    assert!(dir.path().join("last").exists());
    assert_eq!(fx.finish().len(), 3);
}

#[test]
fn retired_or_invalid_arguments_never_execute_or_authorize_a_write() {
    let dir = Directory::new();
    let mut calls = vec![tool_call(
        "legacy",
        "steps",
        json::parse(r#"{"steps":[{"tool":"write","arguments":{"path":"nested","content":"no"}}]}"#)
            .unwrap(),
    )];
    for (index, raw) in [
        r#"{"parallel":true}"#,
        r#"{"parallel":false,"execution":"serial"}"#,
        r#"{"execution":null}"#,
        r#"{"execution":"auto"}"#,
        r#"{"execution":true}"#,
    ]
    .iter()
    .enumerate()
    {
        let Value::Object(mut fields) = json::parse(raw).unwrap() else {
            unreachable!()
        };
        fields.insert("path".into(), Value::string("bad"));
        fields.insert("content".into(), Value::string("no"));
        calls.push(tool_call(
            &index.to_string(),
            "write",
            Value::Object(fields),
        ));
    }
    calls.push(write("blocked", "after_success"));
    let fx = fixture(calls);
    let mut a = agent(&dir, &fx);
    a.run_turn("Do not write", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(receipts.len(), 7);
    for r in receipts {
        skipped(&r);
    }
    for name in ["nested", "bad", "blocked"] {
        assert!(!dir.path().join(name).exists());
    }
    assert_eq!(fx.finish().len(), 2);
}

fn plan(id: &str, status: &str) -> Value {
    tool_call(
        id,
        "todo_list",
        Value::object([
            ("action", Value::string("set")),
            ("title", Value::string("Ship")),
            (
                "tasks",
                Value::Array(vec![Value::object([
                    ("id", Value::string("t1")),
                    ("title", Value::string("Build")),
                    ("status", Value::string(status)),
                ])]),
            ),
        ]),
    )
}

#[test]
fn plans_follow_only_successful_calls_and_survive_resume() {
    let dir = Directory::new();
    let home = Directory::new();
    let update = |id: &str, task: &str| {
        tool_call(
            id,
            "todo_list",
            Value::object([
                ("action", Value::string("update")),
                ("execution", Value::string("after_success")),
                (
                    "tasks",
                    Value::Array(vec![Value::object([
                        ("id", Value::string(task)),
                        ("status", Value::string("done")),
                    ])]),
                ),
            ]),
        )
    };
    let fx = fixture(vec![
        plan("start", "pending"),
        update("finish", "t1"),
        update("invalid", "missing"),
        write("never", "after_success"),
    ]);
    let mut a = agent(&dir, &fx);
    a.enable_sessions(home.path()).unwrap();
    a.run_turn("Plan", &mut |_| Ok(())).unwrap();
    let plan = a.todo_plan().unwrap();
    assert_eq!(plan.revision, 2);
    assert_eq!(plan.tasks[0].status, "done");
    assert!(results(&a)[2].get("error").is_some());
    skipped(&results(&a)[3]);
    let id = a.sessions().unwrap().id();
    drop(a);
    let mut b = agent(&dir, &fx);
    b.enable_sessions(home.path()).unwrap();
    b.resume(&id).unwrap();
    assert_eq!(b.todo_plan().unwrap(), plan);
    assert!(!dir.path().join("never").exists());
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn cancellation_after_a_write_keeps_its_receipt_and_never_replays() {
    let dir = Directory::new();
    let home = Directory::new();
    let fx = HttpFixture::new(vec![(
        200,
        completion(
            "",
            vec![write("one", "serial"), write("two", "after_success")],
        ),
    )]);
    let mut a = agent(&dir, &fx);
    a.enable_sessions(home.path()).unwrap();
    let handle = a.sessions().unwrap();
    let cancel = a.cancellation();
    let err = a
        .run_turn("Run", &mut |e| {
            if let Event::ToolFinished { id, .. } = e
                && id == "one"
            {
                let disk = handle.store().fixture_load(&handle.id()).unwrap();
                assert!(disk.pending.tool.is_none());
                assert_eq!(
                    disk.messages
                        .last()
                        .unwrap()
                        .get("tool_call_id")
                        .and_then(Value::as_str),
                    Some("one")
                );
                cancel.cancel();
            }
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err, "Operation cancelled");
    let id = handle.id();
    drop(handle);
    drop(a);
    fs::write(dir.path().join("one"), "untouched").unwrap();
    let mut b = agent(&dir, &fx);
    b.enable_sessions(home.path()).unwrap();
    b.resume(&id).unwrap();
    let receipts = results(&b);
    assert!(receipts[0].get("bytes_written").is_some());
    skipped(&receipts[1]);
    assert_eq!(
        fs::read_to_string(dir.path().join("one")).unwrap(),
        "untouched"
    );
    assert!(!dir.path().join("two").exists());
    assert_eq!(fx.finish().len(), 1);
}

#[test]
fn waiting_without_collaborators_does_not_confirm_work() {
    let dir = Directory::new();
    let fx = fixture(vec![
        tool_call(
            "wait",
            "agent",
            json::parse(r#"{"action":"wait","timeout_ms":0}"#).unwrap(),
        ),
        write("blocked", "after_success"),
        write("independent", "serial"),
    ]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Wait", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(receipts[0].get("records"), Some(&Value::Array(vec![])));
    assert_eq!(receipts[0].get("timed_out"), Some(&Value::Bool(false)));
    assert!(dir.path().join("independent").is_file());
    assert!(!dir.path().join("blocked").exists());
    skipped(&receipts[1]);
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn partial_search_blocks_a_dependency_but_paging_does_not() {
    let dir = Directory::new();
    fs::write(dir.path().join("invalid"), b"hit\n\xffbad\n").unwrap();
    fs::write(dir.path().join("valid"), "hit\nhit\n").unwrap();
    let search = |path: &str| {
        tool_call(
            &format!("search-{path}"),
            "search",
            Value::object([
                ("query", Value::string("hit")),
                ("path", Value::string(path)),
                ("limit", Value::number(1)),
            ]),
        )
    };
    let fx = fixture(vec![
        search("invalid"),
        read("valid"),
        write("blocked", "after_success"),
        search("valid"),
        write("allowed", "after_success"),
    ]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Search", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(receipts[0].get("errors_count"), Some(&Value::number(1)));
    assert!(receipts[3].get("next_offset").is_some());
    assert!(dir.path().join("allowed").is_file());
    assert!(!dir.path().join("blocked").exists());
    skipped(&receipts[2]);
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn http_errors_keep_the_response_but_block_dependent_writes() {
    let dir = Directory::new();
    let home = Directory::new();
    let server = HttpFixture::new(vec![
        (404, Value::string("missing")),
        (200, Value::string("ok")),
    ]);
    let fetch = |id| {
        tool_call(
            id,
            "web",
            Value::object([
                ("action", Value::string("fetch")),
                ("url", Value::string(&server.endpoint)),
            ]),
        )
    };
    let fx = fixture(vec![
        fetch("missing"),
        write("blocked", "after_success"),
        fetch("ok"),
        write("allowed", "after_success"),
    ]);
    let mut a = agent(&dir, &fx);
    a.enable_sessions(home.path()).unwrap();
    a.run_turn("Fetch", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(receipts[0].get("status"), Some(&Value::number(404)));
    assert!(receipts[0].get("path").is_some());
    assert!(dir.path().join("allowed").is_file());
    assert!(!dir.path().join("blocked").exists());
    skipped(&receipts[1]);
    assert_eq!(server.finish().len(), 2);
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn partial_edit_does_not_authorize_the_next_call() {
    let dir = Directory::new();
    fs::write(dir.path().join("a"), "old").unwrap();
    let edit = tool_call(
        "edit",
        "edit",
        json::parse(
            r#"{"files":[
            {"path":"a","edits":[{"old_text":"old","new_text":"new"}]},
            {"path":"absent","edits":[{"old_text":"old","new_text":"new"}]}
        ]}"#,
        )
        .unwrap(),
    );
    let fx = fixture(vec![edit, write("never", "after_success")]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Edit", &mut |_| Ok(())).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("a")).unwrap(), "new");
    skipped(&results(&a)[1]);
    assert!(!dir.path().join("never").exists());
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn inspect_refusal_blocks_a_conditional_read_only() {
    let dir = Directory::new();
    fs::write(dir.path().join("ok"), "available").unwrap();
    let fx = fixture(vec![
        write("never", "serial"),
        tool_call(
            "blocked",
            "read",
            json::parse(r#"{"path":"ok","execution":"after_success"}"#).unwrap(),
        ),
        read("ok"),
    ]);
    let mut a = agent(&dir, &fx);
    a.modes().set(Mode::Inspect).unwrap();
    a.run_turn("Inspect", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert!(receipts[0].get("error").is_some());
    skipped(&receipts[1]);
    assert!(receipts[2].encode().contains("available"));
    assert!(!dir.path().join("never").exists());
    assert_eq!(fx.finish().len(), 2);
}

#[cfg(unix)]
#[test]
fn a_signaled_command_blocks_a_conditional_write() {
    let dir = Directory::new();
    let command = tool_call(
        "signal",
        "exec",
        json::parse(r#"{"executable":"/bin/sh","args":["-c","kill -TERM $$"]}"#).unwrap(),
    );
    let fx = fixture(vec![command, write("after", "after_success")]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Run", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(receipts[0].get("exit_code"), Some(&Value::Null));
    assert_eq!(receipts[0].get("cancelled"), Some(&Value::Bool(false)));
    assert_eq!(receipts[0].get("timed_out"), Some(&Value::Bool(false)));
    skipped(&receipts[1]);
    assert!(!dir.path().join("after").exists());
    assert_eq!(fx.finish().len(), 2);
}

#[test]
fn a_timeout_blocks_a_conditional_write() {
    let dir = Directory::new();
    let command = tool_call(
        "timeout",
        "bash",
        json::parse(
            r#"{"command":"while :; do sleep 0.02; done","wait_ms":5000,"timeout_seconds":1}"#,
        )
        .unwrap(),
    );
    let fx = fixture(vec![command, write("after", "after_success")]);
    let mut a = agent(&dir, &fx);
    a.run_turn("Run", &mut |_| Ok(())).unwrap();
    let receipts = results(&a);
    assert_eq!(
        receipts[0].get("status").and_then(Value::as_str),
        Some("timed_out")
    );
    skipped(&receipts[1]);
    assert!(!dir.path().join("after").exists());
    assert_eq!(fx.finish().len(), 2);
}
