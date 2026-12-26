use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    mode::Mode,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::fs;

fn edit(id: &str, paths: &[&str]) -> Value {
    let files = paths
        .iter()
        .map(|path| {
            Value::object([
                ("path", Value::string(*path)),
                (
                    "edits",
                    Value::Array(vec![Value::object([
                        ("old_text", Value::string("before")),
                        ("new_text", Value::string("after")),
                    ])]),
                ),
            ])
        })
        .collect();
    tool_call(id, "edit", Value::object([("files", Value::Array(files))]))
}

fn result(agent: &Agent, id: &str) -> Value {
    let archive = agent.archive();
    let messages = archive.messages.lock().unwrap();
    let content = messages
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some(id))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    crate::json::parse(&content).unwrap()
}

#[test]
fn inspect_refuses_the_whole_edit() {
    let project = Directory::new();
    for name in ["a.rs", "b.rs"] {
        fs::write(project.path().join(name), "before\n").unwrap();
    }
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![edit("both", &["a.rs", "b.rs"])])),
        (200, completion("Read only", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Inspect).unwrap();
    agent.run_turn("Rename it", &mut |_| Ok(())).unwrap();
    let refused = result(&agent, "both");
    assert_eq!(
        refused.get("outcome").and_then(Value::as_str),
        Some("unavailable")
    );
    for name in ["a.rs", "b.rs"] {
        assert_eq!(
            fs::read_to_string(project.path().join(name)).unwrap(),
            "before\n"
        );
    }
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn json_text_files_from_the_model_run_and_are_stored_decoded() {
    let project = Directory::new();
    for name in ["a.rs", "b.rs"] {
        fs::write(project.path().join(name), "before\n").unwrap();
    }
    let decoded = edit("text", &["a.rs", "b.rs"]);
    let files = decoded
        .get("function")
        .and_then(|function| function.get("arguments"))
        .and_then(Value::as_str)
        .map(|arguments| crate::json::parse(arguments).unwrap())
        .and_then(|arguments| arguments.get("files").cloned())
        .unwrap();
    let as_text = tool_call(
        "text",
        "edit",
        Value::object([("files", Value::string(files.encode()))]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![as_text])),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Full).unwrap();
    agent.run_turn("Rename it", &mut |_| Ok(())).unwrap();
    for name in ["a.rs", "b.rs"] {
        assert_eq!(
            fs::read_to_string(project.path().join(name)).unwrap(),
            "after\n"
        );
    }
    // History keeps the decoded call, so later requests and trace rows agree.
    let archive = agent.archive();
    let messages = archive.messages.lock().unwrap();
    let call = messages
        .iter()
        .filter_map(|message| message.get("tool_calls").and_then(Value::as_array))
        .flatten()
        .map(|call| crate::conversation::ToolCall::parse(call).unwrap())
        .find(|call| call.id == "text")
        .unwrap();
    let arguments = crate::json::parse(&call.arguments).unwrap();
    std::assert_matches!(arguments.get("files"), Some(Value::Array(_)));
    drop(messages);
    assert_eq!(fixture.finish().len(), 2);
}
