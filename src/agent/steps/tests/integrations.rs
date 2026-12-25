use super::*;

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

#[cfg(unix)]
#[test]
fn a_signaled_command_stops_the_sequence_before_a_write() {
    let project = Directory::new();
    let fixture = fixture(vec![
        step(
            "exec",
            json::parse(r#"{"executable":"/bin/sh","args":["-c","kill -TERM $$"]}"#).unwrap(),
        ),
        write("after.txt", "never"),
    ]);
    let mut agent = agent(&project, &fixture);
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    agent.run_turn("Run the steps", &mut |_| Ok(())).unwrap();

    let results = results(&agent);
    let steps = entries(&results[0].1);
    let command = steps[0].get("result").unwrap();
    assert_eq!(command.get("exit_code"), Some(&Value::Null));
    assert_eq!(command.get("cancelled"), Some(&Value::Bool(false)));
    assert_eq!(command.get("timed_out"), Some(&Value::Bool(false)));
    assert!(!project.path().join("after.txt").exists());
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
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
    agent.modes().set(crate::mode::Mode::Full).unwrap();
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
fn a_media_read_in_steps_reports_the_error_before_the_next_write() {
    let project = Directory::new();
    let home = Directory::new();
    let png = crate::attachments::tests::png(4, 3);
    fs::write(project.path().join("shot.bin"), png).unwrap();
    let fixture = fixture(vec![read("shot.bin"), write("after.txt", "never")]);
    let mut agent = agent(&project, &fixture);
    agent.enable_sessions(home.path()).unwrap();
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    let mut live = None;
    agent
        .run_turn("Inspect the file", &mut |event| {
            if let crate::events::Event::ToolFinished { name, result, .. } = event
                && name == "read"
            {
                live = Some(result);
            }
            Ok(())
        })
        .unwrap();
    let results = results(&agent);
    let steps = entries(&results[0].1);
    let result = steps[0].get("result").unwrap();
    assert!(result.get("view").is_none(), "no view would ever follow");
    let error = result.get("error").and_then(Value::as_str).unwrap();
    assert!(error.contains("read outside steps"), "{error}");
    assert!(!project.path().join("after.txt").exists());
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
    assert_eq!(live.as_ref(), Some(result));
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
    let result = step_result(&call.name, capture.clone());
    let batch = combined(&[call], vec![("browser".into(), result)]);
    assert!(!outcome::is_error("steps", &batch), "{batch:?}");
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
    agent.modes().set(crate::mode::Mode::Full).unwrap();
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
    assert!(outcome::is_error("steps", batch));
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
    assert!(!outcome::is_error("steps", batch), "{batch:?}");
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
