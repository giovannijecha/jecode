use super::*;

#[test]
fn provider_marks_partial_edits_and_unavailable_lsp_as_errors() {
    let files = Value::object([(
        "files",
        Value::Array(vec![
            Value::object([("path", Value::string("edited.txt"))]),
            Value::object([("error", Value::string("replacement not found"))]),
        ]),
    )]);
    assert!(result_failed("edit", &files));
    assert!(!result_failed("read", &files));

    let lsp = |status| Value::object([("status", Value::string(status))]);
    assert!(result_failed("lsp", &lsp("unavailable")));
    assert!(!result_failed("lsp", &lsp("ready")));
}

#[test]
fn moving_a_wait_to_the_background_does_not_hide_or_imply_failure() {
    let steps = [ToolCall {
        id: "chain_s1".into(),
        name: "process".into(),
        arguments: "{}".into(),
    }];
    for (status, error) in [("running", false), ("timed_out", true)] {
        let result = Value::object([
            ("status", Value::string(status)),
            ("moved_to_background", Value::Bool(true)),
        ]);
        assert!(blocks_following_steps("process", &result));
        let batch = combined(&steps, &[("process".into(), result)]);
        assert_eq!(result_failed("steps", &batch), error, "{status}");
    }
}

#[test]
fn json_text_arguments_keep_the_same_cards_after_resume() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("a.txt"), "old").unwrap();
    let files = r#"[{"path":"a.txt","edits":[{"old_text":"old","new_text":"new"}]}]"#;
    let edit = Value::object([("files", Value::string(files))]).encode();
    let write = r#"{"path":"b.txt","content":"text"}"#;
    let fixture = fixture(vec![
        Value::object([
            ("tool", Value::string("edit")),
            ("arguments", Value::string(edit)),
        ]),
        Value::object([
            ("tool", Value::string("write")),
            ("arguments", Value::string(write)),
        ]),
    ]);
    let mut running = agent(&project, &fixture);
    running.enable_sessions(home.path()).unwrap();
    let mut live = Vec::new();
    running
        .run_turn("Do it", &mut |event| {
            if let crate::events::Event::ToolStarted {
                id,
                name,
                arguments,
            } = event
            {
                live.push((id, name, arguments));
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(project.path().join("a.txt")).unwrap(),
        "new"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("b.txt")).unwrap(),
        "text"
    );
    let id = running.sessions().unwrap().id();
    drop(running);

    let mut resumed = agent(&project, &fixture);
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    let restored = resumed
        .sessions()
        .unwrap()
        .snapshot()
        .records()
        .into_iter()
        .filter_map(|record| match record {
            crate::sessions::Record::Tool {
                id,
                name,
                arguments,
                ..
            } => Some((id, name, arguments)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        restored, live,
        "resume must show the calls that actually ran"
    );
}

#[test]
fn an_mcp_success_continues_and_a_server_error_stops_the_rest() {
    for is_error in [false, true] {
        let project = Directory::new();
        let home = Directory::new();
        let rpc = |id, result| {
            (
                200,
                Value::object([
                    ("jsonrpc", Value::string("2.0")),
                    ("id", Value::number(id)),
                    ("result", result),
                ]),
            )
        };
        let remote = HttpFixture::new(vec![
            rpc(
                1,
                Value::object([(
                    "supportedVersions",
                    Value::Array(vec![Value::string("2026-07-28")]),
                )]),
            ),
            rpc(
                2,
                Value::object([(
                    "tools",
                    Value::Array(vec![Value::object([
                        ("name", Value::string("fixture")),
                        (
                            "inputSchema",
                            Value::object([("type", Value::string("object"))]),
                        ),
                    ])]),
                )]),
            ),
            rpc(
                3,
                Value::object([
                    ("content", Value::Array(vec![])),
                    ("isError", Value::Bool(is_error)),
                ]),
            ),
        ]);
        let connection = crate::mcp::Store::new(home.path().to_path_buf())
            .save(&crate::mcp::Connection::draft("Fixture", &remote.endpoint))
            .unwrap();
        let fixture = fixture(vec![
            step(
                "mcp",
                Value::object([
                    ("action", Value::string("call")),
                    ("connection", Value::string(&connection.id)),
                    ("tool", Value::string("fixture")),
                ]),
            ),
            write("after.txt", "finished"),
        ]);
        let mut agent = agent(&project, &fixture);
        agent.configure_mcp(home.path()).unwrap();
        agent.run_turn("Do it", &mut |_| Ok(())).unwrap();
        let results = results(&agent);
        let steps = entries(&results[0].1);
        assert_eq!(
            steps[0]
                .get("result")
                .unwrap()
                .get("outcome")
                .and_then(Value::as_str),
            Some(if is_error { "failed" } else { "completed" })
        );
        assert_eq!(
            project.path().join("after.txt").exists(),
            !is_error,
            "{steps:?}"
        );
        assert_eq!(remote.finish().len(), 3);
    }
}

#[test]
fn an_unavailable_lsp_query_stops_the_rest() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("sample.rs"), "fn sample() {}\n").unwrap();
    let fixture = fixture(vec![
        step(
            "lsp",
            Value::object([
                ("action", Value::string("definition")),
                ("path", Value::string("sample.rs")),
                ("line", Value::number(1)),
                ("column", Value::number(1)),
            ]),
        ),
        write("after.txt", "no"),
    ]);
    let mut agent = agent(&project, &fixture);
    agent.configure_lsp(home.path()).unwrap();
    agent.run_turn("Do it", &mut |_| Ok(())).unwrap();
    let results = results(&agent);
    let steps = entries(&results[0].1);
    assert_eq!(
        steps[0]
            .get("result")
            .unwrap()
            .get("status")
            .and_then(Value::as_str),
        Some("unavailable")
    );
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
    assert!(!project.path().join("after.txt").exists());
}

#[test]
fn a_background_command_timeout_stops_the_rest() {
    let project = Directory::new();
    let fixture = fixture(vec![
        step(
            "bash",
            Value::object([
                ("command", Value::string("while :; do sleep 0.02; done")),
                ("wait_ms", Value::number(2000)),
                ("timeout_seconds", Value::number(1)),
            ]),
        ),
        write("after.txt", "no"),
    ]);
    let mut agent = agent(&project, &fixture);
    agent
        .permissions()
        .set_level(crate::permissions::Level::Full)
        .unwrap();
    agent.run_turn("Do it", &mut |_| Ok(())).unwrap();
    let results = results(&agent);
    let steps = entries(&results[0].1);
    assert_eq!(
        steps[0]
            .get("result")
            .unwrap()
            .get("status")
            .and_then(Value::as_str),
        Some("timed_out")
    );
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
    assert!(!project.path().join("after.txt").exists());
    let messages = agent.messages.lock().unwrap();
    let batch = messages
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some("chain"))
        .unwrap();
    assert_eq!(batch.get("is_error"), Some(&Value::Bool(true)));
}

#[test]
fn a_screenshot_step_keeps_the_capture_without_promising_a_view() {
    let call = ToolCall {
        id: "chain_s1".into(),
        name: "browser".into(),
        arguments: r#"{"action":"screenshot"}"#.into(),
    };
    let capture = Value::object([
        ("screenshot_path", Value::string("tmp:browser/shot.png")),
        ("reference", Value::string("attachment:shot")),
        ("view", Value::string("image")),
        (
            "note",
            Value::string("The image follows in the next user message."),
        ),
    ]);
    let batch = combined(&[call], &[("browser".into(), capture.clone())]);
    assert!(!result_failed("steps", &batch), "{batch:?}");
    let shot = entries(&batch)[0].get("result").unwrap();
    assert_eq!(shot.get("screenshot_path"), capture.get("screenshot_path"));
    assert_eq!(shot.get("reference"), capture.get("reference"));
    assert!(shot.get("view").is_none());
    assert!(shot.get("note").unwrap().as_str().unwrap().contains("read"));
}

fn browser(action: &str) -> Value {
    step(
        "browser",
        Value::object([("action", Value::string(action))]),
    )
}

fn browser_agent(project: &Directory, home: &Directory, fixture: &HttpFixture) -> Agent {
    let mut agent = agent(project, fixture);
    agent.enable_sessions(home.path()).unwrap();
    agent
        .permissions()
        .set_level(crate::permissions::Level::Full)
        .unwrap();
    agent
}

#[test]
fn a_failed_screenshot_stops_dependent_steps() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = fixture(vec![browser("screenshot"), write("after.txt", "no")]);
    let mut agent = browser_agent(&project, &home, &fixture);
    agent
        .run_turn("Capture without an open browser", &mut |_| Ok(()))
        .unwrap();
    let results = results(&agent);
    let batch = &results[0].1;
    assert!(result_failed("steps", batch));
    let steps = entries(batch);
    let failed = steps[0].get("result").unwrap();
    let error = failed.get("error").and_then(Value::as_str).unwrap();
    assert!(error.contains("Browser session not found"), "{error}");
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
    assert!(!project.path().join("after.txt").exists());
}

#[test]
#[ignore = "requires an installed Chromium browser; isolated temporary profile only"]
fn a_screenshot_between_snapshots_can_be_read_after_cleanup_and_resume() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = fixture(vec![
        browser("snapshot"),
        browser("screenshot"),
        browser("snapshot"),
    ]);
    let mut agent = browser_agent(&project, &home, &fixture);
    let opened = agent.tools.execute("browser", r#"{"action":"open"}"#);
    assert!(opened.get("error").is_none(), "{opened:?}");
    agent.run_turn("Capture the page", &mut |_| Ok(())).unwrap();
    let results = results(&agent);
    let batch = &results[0].1;
    assert!(!result_failed("steps", batch), "{batch:?}");
    let [first, middle, last] = entries(batch) else {
        panic!("{batch:?}")
    };
    let first = first.get("result").unwrap().get("snapshot_path").unwrap();
    let last = last.get("result").unwrap().get("snapshot_path").unwrap();
    assert_ne!(first, last);
    let shot = middle.get("result").unwrap();
    let reference = shot.get("reference").unwrap();
    let path = shot.get("screenshot_path").and_then(Value::as_str).unwrap();
    let tmp = agent.tools.temporary().unwrap().path();
    let captures: Vec<_> = fs::read_dir(tmp.join("browser"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "png"))
        .collect();
    assert_eq!(captures, [tmp.join(path.strip_prefix("tmp:").unwrap())]);
    let png = fs::read(&captures[0]).unwrap();

    // No browser or temporary file remains to supply a second capture.
    agent.clean_temporary().unwrap();
    assert!(!captures[0].exists());
    let read_back = |agent: &Agent| {
        let read = agent.tools.execute(
            "read",
            &Value::object([("path", reference.clone())]).encode(),
        );
        assert_eq!(read.get("view").and_then(Value::as_str), Some("image"));
        let saved = read.get("local_path").and_then(Value::as_str).unwrap();
        fs::read(saved).unwrap()
    };
    assert_eq!(read_back(&agent), png);

    // Only the saved batch names the asset, so collection must keep it even
    // when its grace period is skipped.
    let (id, store) = {
        let session = agent.sessions().unwrap();
        (session.id(), session.store())
    };
    drop(agent);
    let asset = reference
        .as_str()
        .unwrap()
        .strip_prefix("attachment:")
        .unwrap();
    let released = std::collections::BTreeSet::from([asset.to_owned()]);
    store
        .attachments()
        .collect(store.attachment_bucket(), &Default::default(), &released)
        .unwrap();
    let mut resumed = browser_agent(&project, &home, &fixture);
    resumed.resume(&id).unwrap();
    assert_eq!(read_back(&resumed), png);
}
