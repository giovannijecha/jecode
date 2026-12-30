use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    json::Value,
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
};

const FINAL_ANSWER: &str = "# Long work fixture completed\nThe command ran once, the connection recovered and original output is retained.\n\n```rust\nlet verified = true;\n```";

fn scenario(directory: &Directory, retry_seconds: u64, delay: &str) -> (Agent, HttpFixture) {
    let call = completion(
        "Running the foreground command.",
        vec![tool_call(
            "once",
            "execute",
            crate::test_support::execute_args(&[
                "append:executions.txt:once\n",
                "pad:69999",
                delay,
            ]),
        )],
    );
    let responses = vec![
        Response::Http(
            503,
            vec![("Retry-After".into(), retry_seconds.to_string())],
            Value::object([(
                "error",
                Value::object([("message", Value::string("Temporary fixture outage"))]),
            )]),
        ),
        Response::Json(200, call),
        Response::Json(
            200,
            completion(
                "The foreground command ran once; report its result.",
                vec![],
            ),
        ),
        Response::Json(200, completion(FINAL_ANSWER, vec![])),
    ];
    let fixture = HttpFixture::streaming_with_wait(responses, Duration::from_secs(180));
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    // The full output is stored separately. Budget for the native prompt and
    // tools plus less than one process preview, without synthetic token usage.
    agent.fixture_compaction_budget(6_000);
    (agent, fixture)
}

fn check_export(export: &Value, outputs: &crate::output::Store) {
    let events = export.get("events").and_then(Value::as_array).unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.get("type").and_then(Value::as_str) == Some("request_recovery"))
    );
    assert!(
        events
            .iter()
            .any(|e| e.get("command").and_then(Value::as_str) == Some("Context compaction"))
    );
    let result = tests::exported_execution(export, "once", 0);
    let stdout = result.get("stdout").unwrap();
    assert_eq!(stdout.get("stored_bytes"), Some(&Value::number(70_000)));
    let reference = stdout.get("reference").and_then(Value::as_str).unwrap();
    let bytes = std::fs::read(outputs.resolve(reference).unwrap()).unwrap();
    assert_eq!(bytes.len(), 70_000);
    assert_eq!(bytes.last(), Some(&b'y'));
    assert!(bytes[..69_999].iter().all(|&byte| byte == b' '));
    let messages = export.get("messages").and_then(Value::as_array).unwrap();
    assert_eq!(
        messages
            .last()
            .unwrap()
            .get("content")
            .and_then(Value::as_str),
        Some(FINAL_ANSWER)
    );
}

#[test]
fn retry_and_compaction_keep_the_original_execution_in_the_export() {
    let directory = Directory::new();
    let (mut agent, fixture) = scenario(&directory, 0, "sleep:0");
    agent
        .enable_sessions(&directory.path().join(".jecode"))
        .unwrap();
    let mut app = App::new(agent, tests::config(&directory), None);
    tests::submit(&mut app, "Run the task");
    tests::submit(&mut app, "/export");
    assert_eq!(app.state.queue.messages(), ["/export"]);
    app.state.editor.insert("draft kept");
    app.edited();
    tests::wait_until(&mut app, |app| {
        app.worker.is_none() && app.state.queue.is_empty()
    });
    drop(app);
    check_session(&directory, fixture);
}

#[test]
#[ignore = "requires an isolated real Windows console and native keyboard input"]
fn long_work_windows_smoke() {
    let directory = Directory::new();
    let evidence = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/long-work-smoke");
    std::fs::create_dir_all(&evidence).unwrap();
    std::fs::write(
        evidence.join("FIXTURE.txt"),
        directory.path().to_string_lossy().as_bytes(),
    )
    .unwrap();
    let (agent, fixture) = scenario(&directory, 3, "sleep:2000");
    eprintln!(
        "Send a task. During retry, queue /export, type draft kept without sending it and resize. After the export finishes, press Ctrl+Q."
    );
    launch(
        agent,
        tests::config(&directory),
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    let text = check_session(&directory, fixture);
    std::fs::write(evidence.join("export.json"), text).unwrap();
    std::fs::write(
        evidence.join("PASSED.txt"),
        "Native retry, compaction, queued local command, draft, resize and export checks passed.",
    )
    .unwrap();
}

fn check_session(directory: &Directory, fixture: HttpFixture) -> String {
    assert_eq!(fixture.finish().len(), 4);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("executions.txt")).unwrap(),
        "once\n"
    );
    let home = directory.path().join(".jecode");
    let store = crate::sessions::Store::new(home, directory.path()).unwrap();
    let listing = store.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    let id = &listing.sessions[0].id;
    let saved = store.fixture_load(id).unwrap();
    assert!(saved.context.from > 1);
    assert_eq!(saved.input.draft.text, "draft kept");
    assert!(saved.input.queued.is_empty());
    assert!(
        saved
            .events
            .iter()
            .any(|event| event.get("command").and_then(Value::as_str) == Some("/export"))
    );
    let export = std::fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("JECODE-SESSION-")
        })
        .unwrap();
    let text = std::fs::read_to_string(export.path()).unwrap();
    let outputs = store.outputs(id, crate::redact::Redactor::empty()).unwrap();
    check_export(&crate::json::parse(&text).unwrap(), &outputs);
    assert!(!text.contains("isolated-fixture-key"));
    text
}
