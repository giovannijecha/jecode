use crate::{
    agent::Agent,
    backend::{ToolCall, openrouter::OpenRouter},
    events::Event,
    json::Value,
    test_support::Directory,
    tools::Tools,
};
use std::{collections::BTreeMap, fs};

fn fixture() -> (Directory, Agent) {
    let directory = Directory::new();
    fs::write(directory.path().join("notes.txt"), "project fixture").unwrap();
    let home = directory.path().join("home");
    let package = home.join("skills/example");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("SKILL.md"),
        "---\nname: example\ndescription: A test skill.\n---\n\nskill fixture\n",
    )
    .unwrap();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.skills.configure(&home);
    agent.refresh_skills();
    agent.context.summary = "history fixture".into();
    (directory, agent)
}

fn read(id: &str, path: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "read".into(),
        arguments: Value::object([("path", Value::string(path))]).encode(),
    }
}

fn execute(agent: &mut Agent, calls: &[ToolCall]) -> (Vec<String>, BTreeMap<String, Value>) {
    let mut trace = Vec::new();
    let mut results = BTreeMap::new();
    agent
        .execute_calls(calls, &mut |event| {
            match event {
                Event::ToolStarted { id, .. } => trace.push(format!("start:{id}")),
                Event::ToolFinished { id, result, .. } => {
                    trace.push(format!("finish:{id}"));
                    results.insert(id, result);
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
    (trace, results)
}

fn assert_reference_page(result: &Value, field: &str, reference: &str, marker: &str) {
    assert!(result.get("error").is_none(), "{result:?}");
    assert_eq!(
        result.get(field).and_then(Value::as_str),
        Some(reference),
        "{result:?}"
    );
    assert!(
        result
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|content| content.contains(marker)),
        "{result:?}"
    );
}

#[test]
fn parallel_read_waves_keep_history_and_skills_on_the_agent() {
    let (_directory, mut agent) = fixture();
    let calls = [
        ("before-a", "notes.txt"),
        ("before-b", "notes.txt"),
        ("history", "history:memory"),
        ("skill", "skill:example"),
        ("after-a", "notes.txt"),
        ("after-b", "notes.txt"),
    ]
    .map(|(id, path)| read(id, path));
    let (trace, results) = execute(&mut agent, &calls);

    assert_eq!(trace.len(), calls.len() * 2, "{trace:?}");
    assert_eq!(
        trace,
        [
            "start:before-a",
            "start:before-b",
            "finish:before-a",
            "finish:before-b",
            "start:history",
            "finish:history",
            "start:skill",
            "finish:skill",
            "start:after-a",
            "start:after-b",
            "finish:after-a",
            "finish:after-b",
        ]
    );
    for id in ["before-a", "before-b", "after-a", "after-b"] {
        assert_eq!(
            results[id].get("content").and_then(Value::as_str),
            Some("1: project fixture"),
            "{id}"
        );
    }
    assert_reference_page(
        &results["history"],
        "history_reference",
        "history:memory",
        "history fixture",
    );
    assert_reference_page(
        &results["skill"],
        "skill_reference",
        "skill:example",
        "skill fixture",
    );
}
