use super::*;
use crate::{
    backend::{Backend, openrouter::OpenRouter},
    effort::Effort,
    json::Value,
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
};

#[test]
#[ignore = "requires a real Windows console; close and resume with manual input"]
fn sessions_windows_smoke() {
    let directory = Directory::new();
    eprintln!("Sessions fixture: {}", directory.path().display());
    eprintln!(
        "Send first task, wait for the answer. Send second task; during its stream send ‘queued follow-up’, then type ‘draft kept’ without sending it. Press Ctrl+Q and confirm. Choose the saved session, inspect recovered input, clear the draft, use Up to withdraw the pending message, clear it, /export and Ctrl+Q."
    );
    let partial = format!(
        "data: {}\n\n",
        Value::object([(
            "choices",
            Value::Array(vec![Value::object([
                (
                    "delta",
                    Value::object([(
                        "content",
                        Value::string("A partial second answer, preserved for recovery.")
                    )])
                ),
                ("finish_reason", Value::Null),
            ])])
        )])
        .encode()
    );
    let fixture = HttpFixture::streaming_with_wait(
        vec![
            Response::Json(
                200,
                completion(
                    "Running the fixture command.",
                    vec![tool_call(
                        "once",
                        "execute",
                        crate::test_support::execute_args(&[
                            "append:executions.txt:once\n",
                            "out:saved tool output\n",
                        ]),
                    )],
                ),
            ),
            Response::Json(
                200,
                completion(
                    "# Saved answer\nThe command ran once.\n\n```rust\nlet value = 1;\n```\n\nReady for the next task.",
                    vec![],
                ),
            ),
            Response::Stream(vec![
                (Duration::from_secs(1), partial),
                (
                    Duration::from_secs(45),
                    ": fixture still waiting\n\n".into(),
                ),
                (Duration::from_secs(1), "data: [DONE]\n\n".into()),
            ]),
        ],
        Duration::from_secs(180),
    );
    let mut client = OpenRouter::fixture(fixture.endpoint.clone());
    client.set_effort(Effort::High);
    let agent = Agent::new(client, Tools::new(directory.path()).unwrap());
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    launch(
        agent,
        tests::config(&directory),
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    let home = directory.path().join(".jecode");
    let store = crate::sessions::Store::new(home, directory.path()).unwrap();
    let listing = store.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    let id = &listing.sessions[0].id;
    let saved = std::fs::read_to_string(
        store
            .session_directory(id)
            .join(crate::sessions::layout::JOURNAL),
    )
    .unwrap();
    assert!(!saved.contains("isolated-fixture-key"));
    let document = store.fixture_load(id).unwrap();
    // Recovery parks an unaccepted prompt instead of submitting it again.
    let mut input = document.input.clone();
    input.recover();
    assert_eq!(input.paused.unwrap().text, "queued follow-up");
    assert_eq!(document.input.draft.text, "draft kept");
    assert_eq!(document.effort, Effort::High);
    std::fs::write(directory.path().join("RESUMING.txt"), &document.id).unwrap();
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    launch(
        agent,
        tests::config(&directory),
        Some(None),
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    assert_eq!(fixture.finish().len(), 3);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("executions.txt")).unwrap(),
        "once\n"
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
        .expect("use /export after resuming");
    let exported = std::fs::read_to_string(export.path()).unwrap();
    assert!(exported.contains("Saved answer"));
    let result = tests::exported_execution(&crate::json::parse(&exported).unwrap(), "once", 0);
    assert_eq!(
        result.get("stdout").unwrap().get("head"),
        Some(&Value::string("saved tool output\n"))
    );
    assert!(exported.contains("partial second answer"));
    assert!(exported.contains("/resume"));
    assert!(!exported.contains("isolated-fixture-key"));
}
