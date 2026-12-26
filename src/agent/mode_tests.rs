use super::*;
use crate::{
    mode::Mode,
    sessions::Document,
    test_support::{Directory, HttpFixture, completion, tool_call},
};
use std::fs;

fn fixture(project: &Directory) -> Agent {
    Agent::with_backend(
        Box::new(OpenRouter::fixture("http://127.0.0.1:1".into())),
        Tools::new(project.path()).unwrap(),
    )
}

fn run(agent: &Agent, name: &str, arguments: Value) -> Value {
    agent.execute_tool(&ToolCall {
        id: "test".into(),
        name: name.into(),
        arguments: arguments.encode(),
    })
}

fn refused(result: &Value) {
    assert_eq!(
        result.get("outcome").and_then(Value::as_str),
        Some("unavailable"),
        "{result:?}"
    );
}

#[test]
fn inspect_is_the_unconfigured_mode_and_checks_unadvertised_calls() {
    let project = Directory::new();
    let agent = fixture(&project);
    assert_eq!(agent.modes.current(), Mode::Inspect);
    let path = project.path().join("file");
    fs::write(&path, "original").unwrap();
    for (name, args) in [
        ("write", r#"{"path":"file","content":"no"}"#),
        ("write", r#"{"path":"tmp:notes","content":"no"}"#),
        (
            "edit",
            r#"{"path":"file","edits":[{"old_text":"original","new_text":"no"}]}"#,
        ),
        ("bash", r#"{"command":"echo bad > file"}"#),
        ("exec", r#"{"executable":"fixture","tty":true}"#),
        ("browser", r#"{"action":"open"}"#),
        ("agent", r#"{"action":"integrate"}"#),
        ("web", r#"{"action":"download","method":"POST"}"#),
        ("web", r#"{"action":"fetch","method":"GET","body":""}"#),
        ("web", r#"{"action":"crawl","method":"HEAD"}"#),
    ] {
        refused(&run(&agent, name, crate::json::parse(args).unwrap()));
    }
    for action in ["write", "stop", "interrupt", "resize"] {
        refused(&run(
            &agent,
            "process",
            Value::object([("action", Value::string(action))]),
        ));
    }
    assert_eq!(fs::read_to_string(path).unwrap(), "original");
    assert!(agent.processes().processes().unwrap().is_empty());
}

#[test]
fn outside_discovery_returns_paths_that_read_the_same_file_in_full() {
    let project = Directory::new();
    let other = Directory::new();
    fs::write(project.path().join("notes"), "local").unwrap();
    fs::write(other.path().join("notes"), "external").unwrap();
    let agent = fixture(&project);
    for (name, rows, path) in [
        ("list", "entries", other.path().to_path_buf()),
        ("search", "blocks", other.path().to_path_buf()),
        ("search", "blocks", other.path().join("notes")),
    ] {
        let mut args = Value::object([("path", Value::string(path.to_string_lossy()))]);
        if name == "search"
            && let Value::Object(fields) = &mut args
        {
            fields.insert("query".into(), Value::string("external"));
        }
        agent.modes().set(Mode::Inspect).unwrap();
        refused(&run(&agent, name, args.clone()));
        agent.modes().set(Mode::Full).unwrap();
        let result = run(&agent, name, args);
        let row = &result.get(rows).and_then(Value::as_array).unwrap()[0];
        let read = run(
            &agent,
            "read",
            Value::object([("path", row.get("path").unwrap().clone())]),
        );
        assert!(
            read.encode().contains("external"),
            "{name}: {result:?} => {read:?}"
        );
    }
}

#[test]
fn a_mode_change_during_projection_cannot_mix_instructions_and_tools() {
    let project = Directory::new();
    let agent = fixture(&project);
    let environment = agent.environment();
    agent.modes().set(Mode::Full).unwrap();
    let messages = agent.messages.lock().unwrap();
    let request = agent.instructed_context(&agent.context, &environment, &messages);
    assert!(
        request
            .iter()
            .any(|message| message.encode().contains("Mode: Inspect"))
    );
    let tools = crate::tools::advertised_definitions(true, request.first());
    assert!(!tools.encode().contains("\"name\":\"write\""));
}

#[test]
fn a_prepared_write_observes_a_mode_change_after_the_preceding_read() {
    let dir = Directory::new();
    fs::write(dir.path().join("source"), "ok").unwrap();
    for policy in ["after_success", "parallel"] {
        let mut agent = fixture(&dir);
        let modes = agent.modes();
        modes.set(Mode::Full).unwrap();
        let mut calls = vec![ToolCall {
            id: "read".into(),
            name: "read".into(),
            arguments: r#"{"path":"source"}"#.into(),
        }];
        for path in ["a", "b"] {
            calls.push(ToolCall {
                id: path.into(),
                name: "write".into(),
                arguments: Value::object([
                    ("path", Value::string(path)),
                    ("content", Value::string("never")),
                    ("execution", Value::string(policy)),
                ])
                .encode(),
            });
        }
        let mut results = Vec::new();
        agent
            .execute_calls(&calls, &mut |event| {
                if let Event::ToolFinished { id, result, .. } = event {
                    if id == "read" {
                        modes.set(Mode::Inspect)?;
                    }
                    results.push(result);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(results.len(), 3);
        assert!(results[0].get("content").is_some());
        refused(&results[1]);
        if policy == "parallel" {
            refused(&results[2]);
        } else {
            assert_eq!(
                results[2].get("outcome").and_then(Value::as_str),
                Some("not_executed")
            );
        }
        for path in ["a", "b"] {
            assert!(!dir.path().join(path).exists());
        }
    }
}

#[test]
fn automatic_and_declared_batches_use_the_current_mode() {
    let project = Directory::new();
    let other = Directory::new();
    let external = other.path().join("source");
    fs::write(&external, "outside marker").unwrap();
    let read = |id| {
        tool_call(
            id,
            "read",
            Value::object([("path", Value::string(external.to_string_lossy()))]),
        )
    };
    let write = |id: &str| {
        tool_call(
            id,
            "write",
            Value::object([
                ("path", Value::string(id)),
                ("content", Value::string("changed")),
                ("execution", Value::string("parallel")),
            ]),
        )
    };
    let server = HttpFixture::new(vec![
        (
            200,
            completion(
                "Checking",
                vec![read("r1"), read("r2"), write("w1"), write("w2")],
            ),
        ),
        (200, completion("Done", vec![])),
        (
            200,
            completion(
                "Checking",
                vec![read("r3"), read("r4"), write("w3"), write("w4")],
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(server.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Inspect).unwrap();
    agent.run_turn("Inspect", &mut |_| Ok(())).unwrap();
    assert!(!project.path().join("w1").exists());
    assert!(!project.path().join("w2").exists());
    agent.modes().set(Mode::Full).unwrap();
    agent.run_turn("Work", &mut |_| Ok(())).unwrap();
    let requests = server.finish();
    let tools = |index: usize| requests[index].body.get("tools").unwrap().encode();
    assert!(!tools(0).contains("\"name\":\"write\""));
    assert!(tools(2).contains("\"name\":\"write\""));
    assert!(
        !requests[0]
            .body
            .encode()
            .contains(crate::tools::schema::INSPECT)
    );
    let first = requests[1].body.get("messages").unwrap().encode();
    assert!(!first.contains("outside marker"));
    assert!(first.matches("unavailable").count() >= 4);
    assert!(requests[3].body.encode().contains("outside marker"));
    for file in ["w3", "w4"] {
        assert_eq!(
            fs::read_to_string(project.path().join(file)).unwrap(),
            "changed"
        );
    }
}

#[test]
fn inspect_catalog_restricts_nested_actions_and_respects_delegation() {
    let project = Directory::new();
    let home = Directory::new();
    let mut agent = fixture(&project);
    agent.questions().set_available(true);
    assert!(
        agent
            .current_system_message()
            .get(crate::tools::schema::ASK_USER)
            .is_none()
    );
    agent.enable_sessions(home.path()).unwrap();
    let system = agent.current_system_message();
    for main in [true, false] {
        let tools = crate::tools::advertised_definitions(main, Some(&system));
        assert_eq!(
            tools.encode().len(),
            crate::tools::encoded_size_for(main, Some(&system))
        );
        let definitions = tools.as_array().unwrap();
        let find = |name: &str| {
            definitions
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
        };
        for name in ["read", "search", "list", "web", "process", "todo_list"] {
            assert!(find(name).is_some());
        }
        assert!(find("steps").is_none());
        assert!(find("goal").is_none());
        for name in ["agent", "ask_user"] {
            assert_eq!(find(name).is_some(), main);
        }
        for name in ["exec", "write", "edit", "bash", "browser"] {
            assert!(find(name).is_none());
        }
        for name in ["process", "web", "agent"] {
            let Some(tool) = find(name) else { continue };
            let props = tool.get("parameters").unwrap().get("properties").unwrap();
            let actions = props
                .get("action")
                .unwrap()
                .get("enum")
                .unwrap()
                .as_array()
                .unwrap();
            assert_eq!(
                actions,
                Mode::Inspect
                    .actions(name)
                    .unwrap()
                    .iter()
                    .copied()
                    .map(Value::string)
                    .collect::<Vec<_>>()
            );
            for field in ["body", "key", "text", "expected_review_token", "paths"] {
                assert!(props.get(field).is_none());
            }
        }
    }
}

#[test]
fn new_session_archives_its_own_mode_not_the_previous_sessions() {
    let home = Directory::new();
    let project = Directory::new();
    let mut agent = fixture(&project);
    agent.enable_sessions(home.path()).unwrap();
    agent.modes().set(Mode::Full).unwrap();
    agent
        .start_new(agent.model().into(), agent.effort())
        .unwrap();
    assert_eq!(agent.modes().current(), Mode::Inspect);
    let saved = agent.sessions().unwrap().snapshot();
    assert_eq!(
        saved.messages[0].get("content"),
        agent.current_system_message().get("content")
    );
}

#[test]
fn resume_restores_the_last_mode_not_the_users_new_default() {
    let home = Directory::new();
    let project = Directory::new();
    let mut agent = fixture(&project);
    agent.enable_sessions(home.path()).unwrap();
    agent.prepare_turn("Inspect this project").unwrap();
    let handle = agent.sessions().unwrap();
    let id = handle.id();
    agent.modes().set(Mode::Full).unwrap();
    agent.modes().set(Mode::Inspect).unwrap();
    agent.save_session().unwrap();
    let mut legacy = handle.snapshot().value();
    if let Value::Object(fields) = &mut legacy {
        fields.remove("mode");
        fields.insert("permissions".into(), Value::string("full"));
        fields.insert("events".into(), Value::Array(vec![]));
    }
    assert_eq!(
        Document::parse(&legacy).unwrap().current_mode(),
        Mode::Inspect
    );
    drop(handle);
    drop(agent);
    let mut resumed = fixture(&project);
    resumed.modes().set_default(Mode::Full);
    resumed.enable_sessions(home.path()).unwrap();
    assert_eq!(resumed.modes().current(), Mode::Full);
    resumed.resume(&id).unwrap();
    assert_eq!(resumed.modes().current(), Mode::Inspect);
    assert_eq!(resumed.modes().default_mode(), Mode::Full);
}

#[test]
fn failed_collaborator_restore_keeps_the_original_session_and_mode() {
    for (current, target) in [(Mode::Inspect, Mode::Full), (Mode::Full, Mode::Inspect)] {
        check_failed_restore(current, target);
    }
}

fn check_failed_restore(current: Mode, target: Mode) {
    let home = Directory::new();
    let project = Directory::new();
    let mut agent = fixture(&project);
    agent.enable_sessions(home.path()).unwrap();
    agent.modes().set(target).unwrap();
    agent.prepare_turn("Target conversation").unwrap();
    let handle = agent.sessions().unwrap();
    let id = handle.id();
    handle
        .append_event(
            &agent.archive(),
            Value::object([
                ("type", Value::string("collaboration")),
                ("kind", Value::string("created")),
                ("sequence", Value::number(1)),
                (
                    "records",
                    Value::Array(vec![Value::object([
                        ("id", Value::string("a1")),
                        ("log", Value::Array(vec![])),
                    ])]),
                ),
            ]),
        )
        .unwrap();
    drop(handle);
    drop(agent);
    let mut resumed = fixture(&project);
    resumed.modes().set_default(current);
    resumed.enable_sessions(home.path()).unwrap();
    let original = resumed.sessions().unwrap().id();
    assert_eq!(
        resumed.resume(&id).unwrap_err(),
        "Invalid collaborator number"
    );
    assert_eq!(resumed.sessions().unwrap().id(), original);
    assert_eq!(resumed.modes().current(), current);
    assert!(resumed.collaboration().snapshot().is_empty());
    assert!(
        !resumed
            .transport_messages()
            .iter()
            .any(|message| message.encode().contains("Target conversation"))
    );
    resumed.save_session().unwrap();
}
