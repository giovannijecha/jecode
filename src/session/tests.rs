use super::*;
use crate::backend::openrouter::OpenRouter;
use crate::config::{Settings, Store};
use crate::json::Value;
use crate::test_support::{Directory, HttpFixture};
use crate::tools::Tools;
use std::io::Cursor;

fn response(text: &str) -> Value {
    Value::object([(
        "choices",
        Value::Array(vec![Value::object([
            ("finish_reason", Value::string("stop")),
            (
                "message",
                Value::object([
                    ("role", Value::string("assistant")),
                    ("content", Value::string(text)),
                ]),
            ),
        ])]),
    )])
}

#[test]
fn failed_plain_direct_write_records_only_a_safe_command_label() {
    let home = Directory::new();
    let project = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(home.path().to_path_buf()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let mut output = Vec::new();
    let mut status = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut Cursor::new(
            "/process write missing SECRET_DIRECT_INPUT_42\n/process write SECRET_AS_ID\n/exit\n",
        ),
        &mut output,
        &mut status,
        Vec::new(),
    )
    .unwrap();
    let archive = format!(
        "{:?}{:?}",
        agent.archive().messages.lock().unwrap(),
        agent.archive().events.lock().unwrap()
    );
    assert!(!archive.contains("SECRET_DIRECT_INPUT_42"));
    assert!(!archive.contains("SECRET_AS_ID"));
    assert!(archive.contains("/process write [direct input]"));
    let status = String::from_utf8(status).unwrap();
    assert!(!status.contains("SECRET_DIRECT_INPUT_42"));
    assert!(!status.contains("SECRET_AS_ID"));
}

#[test]
fn skills_command_lists_local_catalog_and_skips_malformed_entries_without_an_api_request() {
    let home = Directory::new();
    let project = Directory::new();
    let skills = home.path().join("skills");
    std::fs::create_dir_all(skills.join("review")).unwrap();
    std::fs::create_dir_all(skills.join("broken")).unwrap();
    std::fs::write(
        skills.join("review/SKILL.md"),
        "---\nname: review\ndescription: Inspect a change.\n---\n\n# Review\n",
    )
    .unwrap();
    std::fs::write(skills.join("broken/SKILL.md"), "missing frontmatter").unwrap();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(home.path().to_path_buf()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let mut output = Vec::new();
    let mut status = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut Cursor::new("/skills\n/skills extra\n/exit\n"),
        &mut output,
        &mut status,
        Vec::new(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("1 available skill · 1 skipped"), "{output}");
    assert!(output.contains("review  Inspect a change."), "{output}");
    assert!(output.contains("Skipped"), "{output}");
    assert!(output.contains("Unknown command"), "{output}");
    assert!(status.is_empty(), "{}", String::from_utf8_lossy(&status));
    assert!(
        agent
            .archive()
            .messages
            .lock()
            .unwrap()
            .iter()
            .all(|message| { message.get("role").and_then(Value::as_str) == Some("system") })
    );
}

#[test]
fn skills_command_explains_an_empty_catalog() {
    let home = Directory::new();
    let project = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(home.path().to_path_buf()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let mut output = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut Cursor::new("/skills\n/exit\n"),
        &mut output,
        &mut Vec::new(),
        Vec::new(),
    )
    .unwrap();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("No skills installed.")
    );
}

#[test]
fn interactive_session_recovers_from_api_errors_and_can_clear_history() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            401,
            Value::object([(
                "error",
                Value::object([("message", Value::string("Invalid fixture credential"))]),
            )]),
        ),
        (200, response("Recovered.")),
        (200, response("Fresh conversation.")),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut input =
        Cursor::new("First question\nTry again\n/export\n/clear\nFresh question\n/export\n/exit\n");
    let mut output = Vec::new();
    let mut events = Vec::new();
    let mut config = SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    chat(
        &mut agent,
        &mut config,
        &mut input,
        &mut output,
        &mut events,
        Vec::new(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Recovered."));
    assert!(output.contains("Conversation cleared."));
    assert!(output.contains("Fresh conversation."));
    assert!(output.contains("Exported conversation to"));
    let exports: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("JECODE-SESSION-")
        })
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect();
    assert_eq!(exports.len(), 2);
    assert!(
        exports
            .iter()
            .any(|text| text.contains("Recovered.") && !text.contains("Fresh conversation."))
    );
    assert!(
        exports
            .iter()
            .any(|text| text.contains("Fresh conversation.") && !text.contains("First question"))
    );
    assert!(String::from_utf8(events).unwrap().contains("HTTP 401"));
    let requests = fixture.finish();
    let messages = crate::test_support::request_messages(&requests[2].body);
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[1].get("content").unwrap().as_str(),
        Some("Fresh question")
    );
}

#[test]
fn plain_effort_only_confirms_a_saved_selection() {
    use crate::effort::Effort;
    use std::fs;

    let directory = Directory::new();
    let home = directory.path().join(".jecode");
    let fixture = HttpFixture::new(vec![(200, response("Ready"))]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.set_effort(Effort::High);
    agent.enable_sessions(&home).unwrap();
    agent.run_turn("Start", &mut |_| Ok(())).unwrap();
    let mut config = SessionConfig {
        store: Store::new(home),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let handle = agent.sessions().unwrap();
    let path = handle.store().fixture_journal(&handle.id());
    let permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    let mut output = Vec::new();
    let mut change = |agent: &mut Agent, output: &mut Vec<u8>| {
        config.change_effort(agent, Some("default"), &mut Cursor::new(""), output)
    };
    let before = agent.effort();
    let result = change(&mut agent, &mut output);
    fs::set_permissions(&path, permissions).unwrap();
    let error = result.unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    assert!(output.is_empty());
    assert_eq!(agent.effort(), before);
    assert_eq!(handle.snapshot().effort, before);

    change(&mut agent, &mut output).unwrap();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Effort set to default")
    );
    assert_eq!(
        handle.store().read(&handle.id()).unwrap().effort,
        Effort::Default
    );
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn plain_model_search_uses_catalog_efforts_or_default_when_unavailable() {
    use crate::effort::Effort;
    let catalog = |level: &str| {
        Value::object([(
            "data",
            Value::Array(vec![Value::object([
                ("id", Value::string("fixture/new")),
                (
                    "supported_parameters",
                    Value::Array(vec![Value::string("tools")]),
                ),
                (
                    "reasoning",
                    Value::object([(
                        "supported_efforts",
                        Value::Array(vec![Value::string(level)]),
                    )]),
                ),
            ])]),
        )])
    };
    for (reply, expected) in [
        ((200, catalog("high")), Effort::High),
        ((400, Value::Null), Effort::Default),
    ] {
        let directory = Directory::new();
        let fixture = HttpFixture::new(vec![(200, catalog("low")), reply]);
        let mut agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        );
        let mut config = SessionConfig {
            store: Store::new(directory.path().join(".jecode")),
            settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
        };
        config
            .change_model(
                &mut agent,
                None,
                &mut Cursor::new("new\n1\n2\n"),
                &mut Vec::new(),
            )
            .unwrap();
        assert_eq!(agent.model(), "fixture/new");
        assert_eq!(agent.effort(), expected);
        assert_eq!(fixture.finish().len(), 2);
    }
}

#[test]
fn model_command_preserves_context_and_does_not_change_saved_defaults() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, response("Before.")), (200, response("After."))]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let mut input =
        Cursor::new("First task\n/help\n/goal\n/model fixture/new\nSecond task\n/exit\n");
    let mut output = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut input,
        &mut output,
        &mut Vec::new(),
        Vec::new(),
    )
    .unwrap();
    assert_eq!(agent.model(), "fixture/new");
    assert!(config.store.load().unwrap().is_none());
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Unknown command"));
    assert!(output.contains("Model set to fixture/new"));
    let requests = fixture.finish();
    assert_eq!(
        requests[1].body.get("model").and_then(Value::as_str),
        Some("fixture/new")
    );
    assert_eq!(
        crate::test_support::request_messages(&requests[1].body).len(),
        4
    );
}

#[test]
fn retired_commands_stay_local_and_preserve_defaults_and_working_files() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    agent
        .enable_sessions(&directory.path().join(".jecode"))
        .unwrap();
    let file = agent.temporary_path().join("keep.txt");
    std::fs::write(&file, "keep").unwrap();
    let mut input = Cursor::new("/routing\n/routing auto\n/tmp\n/tmp clean\n/exit\n");
    let mut output = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut input,
        &mut output,
        &mut Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert_eq!(output.matches("Unknown command").count(), 4, "{output}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep");
    assert!(fixture.finish().is_empty());
    assert!(config.store.load().unwrap().is_none());
}

#[test]
fn plain_quit_alias_is_local_and_accepts_mixed_case() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    let mut config = SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    let mut output = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut Cursor::new("/HeLp\n/QuIt\nThis must not be sent\n"),
        &mut output,
        &mut Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(!output.contains("/init"));
    assert!(output.contains("/exit"));
    assert!(!output.contains("/quit"));
    assert!(fixture.finish().is_empty());
}
