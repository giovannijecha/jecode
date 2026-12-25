use super::*;

#[test]
fn nonzero_child_command_marks_failed_check() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "check",
                    "bash",
                    Value::object([("command", Value::string("exit 1"))]),
                )],
            ),
        ),
        (
            200,
            completion("The check failed; report returned.", vec![]),
        ),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let observer = parent.collaboration();
    observer
        .create(
            project.path(),
            crate::collaboration::Spec {
                title: "Failing check".into(),
                instructions: "Run a failing command and report".into(),
                context: String::new(),
            },
            |root| {
                let child = Agent::new(
                    OpenRouter::fixture(fixture.endpoint.clone()),
                    Tools::new(root)?,
                );
                child.modes().set(crate::mode::Mode::Full)?;
                Ok(child)
            },
        )
        .unwrap();
    observer.release_created(&["a1".into()]);
    let started = Instant::now();
    let records = loop {
        let records = observer.snapshot();
        if records
            .first()
            .is_some_and(|record| value(record, "state") == "returned")
        {
            break records;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    };
    observer.stop_all();
    assert_eq!(fixture.finish().len(), 2);
    assert_eq!(
        records[0].get("checks").unwrap().encode(),
        r#"["bash exit 1 → exit 1"]"#
    );
    let state = State {
        width: 100,
        height: 24,
        collaboration: records,
        ..State::default()
    };
    assert_eq!(
        status(&state.collaboration[0]),
        "failed check · main review"
    );
}

#[test]
fn delayed_child_return_restarts_idle_main_without_a_user_message() {
    let project = Directory::new();
    let home = Directory::new();
    let main_fixture = HttpFixture::new(vec![
        (200, completion("Main finished while child works.", vec![])),
        (200, completion("Reviewed the child report.", vec![])),
    ]);
    let child_fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Checking.",
                vec![tool_call(
                    "delay",
                    "bash",
                    Value::object([("command", Value::string("sleep 0.3"))]),
                )],
            ),
        ),
        (200, completion("Child report after check.", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(main_fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Full).unwrap();
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let mut app = App::new(
        parent,
        SessionConfig {
            store: Store::new(home.path().join("config")),
            settings,
        },
        None,
    );
    app.state.editor.insert("Begin the main task");
    app.submit().unwrap();
    let started = Instant::now();
    while app.worker.is_some() {
        app.poll().unwrap();
        assert!(started.elapsed() < Duration::from_secs(6));
        thread::sleep(Duration::from_millis(5));
    }
    app.state.editor.insert("Unsent follow-up draft");
    app.state.editor.cursor = 7;
    let draft = app.state.editor.clone();
    let observer = app.agent.as_ref().unwrap().collaboration();
    observer
        .create(
            project.path(),
            crate::collaboration::Spec {
                title: "Delayed child".into(),
                instructions: "Check and report".into(),
                context: String::new(),
            },
            |root| {
                Ok(Agent::new(
                    OpenRouter::fixture(child_fixture.endpoint.clone()),
                    Tools::new(root)?,
                ))
            },
        )
        .unwrap();
    observer
        .receipt("created", None, 0, "Agents", vec!["a1".into()])
        .unwrap();
    observer.release_created(&["a1".into()]);
    let mut saw_return = false;
    let mut restarted = false;
    while started.elapsed() < Duration::from_secs(8) {
        app.poll().unwrap();
        saw_return |= app.state.items.iter().any(|item| {
            matches!(item, Item::Tool { name, result: Some(event), .. }
            if name == "collaboration" && value(event, "kind") == "returned")
        });
        restarted |= saw_return && app.worker.is_some();
        if restarted && app.worker.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        saw_return && restarted,
        "idle main did not resume after child return"
    );
    assert_eq!(app.state.editor, draft);
    assert!(app.state.items.iter().any(
        |item| matches!(item, Item::Text { text, .. } if text == "Reviewed the child report.")
    ));
    assert_eq!(
        app.state
            .items
            .iter()
            .filter(|item| matches!(
                item,
                Item::Text {
                    kind: crate::tui::state::Kind::User,
                    ..
                }
            ))
            .count(),
        1
    );
    observer.stop_all();
    let requests = main_fixture.finish();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .body
            .encode()
            .contains("Child report after check.")
    );
    assert_eq!(child_fixture.finish().len(), 2);
}

#[test]
fn explicit_main_stop_disables_automatic_collaborator_continuation() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Stopped turn", vec![]))]);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let mut app = App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        SessionConfig {
            store: Store::new(directory.path().join("config")),
            settings,
        },
        None,
    );
    app.worker = Some(crate::tui::Worker::start(
        app.agent.take().unwrap(),
        crate::attachments::Prompt::plain("Stop me"),
    ));
    app.stop();
    app.show_collaboration(receipt(vec![record(1, "returned")]));
    assert!(!app.collaboration_auto_resume);
    assert!(!app.start_collaboration_continuation());
}

#[test]
fn failed_review_is_visible_without_a_generic_agent_card() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let mut app = App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        SessionConfig {
            store: Store::new(directory.path().join("config")),
            settings,
        },
        None,
    );
    app.worker_event(crate::events::Event::ToolStarted {
        id: "agent-1".into(),
        name: "agent".into(),
        arguments: Value::object([("action", Value::string("review"))]),
    });
    app.worker_event(crate::events::Event::ToolFinished {
        id: "agent-1".into(),
        name: "agent".into(),
        summary: "Report review failed".into(),
        result: Value::object([("error", Value::string("Report review failed"))]),
    });
    assert!(
        !app.state
            .items
            .iter()
            .any(|item| matches!(item, Item::Tool { name, .. } if name == "agent"))
    );
    assert!(
        app.state
            .items
            .iter()
            .any(|item| matches!(item, Item::Text {
        kind: crate::tui::state::Kind::Error, text,
    } if text.contains("Report review failed")))
    );
}

#[test]
fn inspection_and_edit_history_keep_their_tool_cards() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let mut app = App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        SessionConfig {
            store: Store::new(directory.path().join("config")),
            settings,
        },
        None,
    );
    for (id, action) in [("inspect-1", "inspect"), ("diff-1", "diff")] {
        app.worker_event(crate::events::Event::ToolStarted {
            id: id.into(),
            name: "agent".into(),
            arguments: Value::object([
                ("action", Value::string(action)),
                ("id", Value::string("a1")),
                ("display_number", Value::number(1)),
            ]),
        });
        app.worker_event(crate::events::Event::ToolFinished {
            id: id.into(),
            name: "agent".into(),
            summary: format!("{action} complete"),
            result: if action == "inspect" {
                record(1, "returned")
            } else {
                Value::object([
                    ("source", Value::string("recorded_tool_changes")),
                    ("files", Value::Array(vec![Value::string("src/search.rs")])),
                ])
            },
        });
    }
    let cards = app
        .state
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Tool {
                arguments, result, ..
            } => Some((
                arguments.get("action").and_then(Value::as_str).unwrap(),
                result.as_ref(),
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].0, "inspect");
    assert_eq!(cards[1].0, "diff");
    assert_eq!(
        cards[1].1.unwrap().get("source").and_then(Value::as_str),
        Some("recorded_tool_changes")
    );
    assert!(!all(&app.state).contains("Ctrl+O"));
}

#[test]
fn list_distinguishes_runtime_failure_from_failed_check() {
    let mut state = State {
        width: 100,
        height: 24,
        collaboration: vec![record(1, "failed")],
        ..State::default()
    };
    assert_eq!(status(&state.collaboration[0]), "failed · main review");
    let mut check = record(1, "returned");
    if let Value::Object(fields) = &mut check {
        fields.insert(
            "checks".into(),
            Value::Array(vec![Value::string("cargo test failed")]),
        );
        fields.insert(
            "tools".into(),
            Value::Array(vec![Value::object([
                ("name", Value::string("exec")),
                ("text", Value::string("cargo test failed")),
                ("result", Value::object([("exit_code", Value::number(1))])),
            ])]),
        );
    }
    state.collaboration = vec![check];
    assert_eq!(
        status(&state.collaboration[0]),
        "failed check · main review"
    );
}
