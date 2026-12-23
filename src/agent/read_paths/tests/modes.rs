use super::*;
use crate::{
    mode::Mode,
    test_support::{HttpFixture, completion, link_directory, tool_call},
};
fn batch(id: &str, paths: Vec<Value>) -> Value {
    tool_call(id, "read", Value::object([("paths", Value::Array(paths))]))
}

fn result(agent: &Agent, id: &str) -> Value {
    let archive = agent.archive();
    let messages = archive.messages.lock().unwrap();
    let content = messages
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some(id))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap();
    crate::json::parse(content).unwrap()
}

fn named<'a>(files: &'a [Value], index: usize, path: &str) -> &'a Value {
    assert_eq!(files[index].get("path").and_then(Value::as_str), Some(path));
    &files[index]
}

#[test]
fn invalid_batch_arguments_report_their_error_without_requesting_access() {
    let project = Directory::new();
    let outside = Directory::new();
    let file = outside.path().join("outside.txt");
    fs::write(&file, "outside marker\n").unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call(
                        "invalid",
                        "read",
                        Value::object([
                            ("path", Value::string("inside.txt")),
                            (
                                "paths",
                                Value::Array(vec![Value::string(file.to_string_lossy())]),
                            ),
                        ]),
                    ),
                    tool_call(
                        "invalid-parallel",
                        "read",
                        Value::object([
                            (
                                "paths",
                                Value::Array(vec![Value::string(file.to_string_lossy())]),
                            ),
                            ("parallel", Value::string("true")),
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion("Understood", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Inspect).unwrap();
    agent.run_turn("Compare files", &mut |_| Ok(())).unwrap();
    let invalid = result(&agent, "invalid");
    assert_eq!(
        invalid.get("error").and_then(Value::as_str),
        Some("Use path or paths, not both")
    );
    assert!(invalid.get("outcome").is_none());
    assert!(!invalid.encode().contains("outside marker"));
    let invalid_parallel = result(&agent, "invalid-parallel");
    assert_eq!(
        invalid_parallel.get("error").and_then(Value::as_str),
        Some("parallel must be a boolean")
    );
    assert!(invalid_parallel.get("outcome").is_none());
    assert!(!invalid_parallel.encode().contains("outside marker"));
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn full_reads_mixed_outside_and_missing_paths_in_order() {
    let project = Directory::new();
    let other = Directory::new();
    fs::write(project.path().join("inside.txt"), "inside marker\n").unwrap();
    let outside = other.path().join("outside.txt");
    fs::write(&outside, "outside marker\n").unwrap();
    link_directory(other.path(), &project.path().join("alias"));
    let outside = outside.to_string_lossy().into_owned();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![batch(
                    "mixed",
                    vec![
                        Value::string("inside.txt"),
                        Value::string("history:requests"),
                        Value::number(7),
                        Value::string("missing.txt"),
                        Value::string(&outside),
                        Value::string("alias/outside.txt"),
                    ],
                )],
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Full).unwrap();
    agent.run_turn("Compare files", &mut |_| Ok(())).unwrap();
    let result = result(&agent, "mixed");
    let files = result.get("files").and_then(Value::as_array).unwrap();
    assert_eq!(files.len(), 6);
    assert!(
        named(files, 0, "inside.txt")
            .encode()
            .contains("inside marker")
    );
    assert!(named(files, 1, "history:requests").get("error").is_none());
    assert!(files[2].get("error").is_some());
    assert!(named(files, 3, "missing.txt").get("error").is_some());
    assert!(
        named(files, 4, &outside)
            .encode()
            .contains("outside marker")
    );
    assert!(
        named(files, 5, "alias/outside.txt")
            .encode()
            .contains("outside marker")
    );
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn inspect_refuses_a_batch_with_a_link_to_an_outside_file() {
    let project = Directory::new();
    let other = Directory::new();
    fs::write(project.path().join("inside.txt"), "inside marker\n").unwrap();
    fs::write(other.path().join("outside.txt"), "outside marker\n").unwrap();
    link_directory(other.path(), &project.path().join("alias"));
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![batch(
                    "blocked",
                    vec![
                        Value::string("inside.txt"),
                        Value::string("alias/outside.txt"),
                    ],
                )],
            ),
        ),
        (200, completion("Understood", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(Mode::Inspect).unwrap();
    agent.run_turn("Compare files", &mut |_| Ok(())).unwrap();
    let refused = result(&agent, "blocked");
    assert_eq!(
        refused.get("outcome").and_then(Value::as_str),
        Some("unavailable")
    );
    assert!(refused.get("files").is_none(), "nothing in the batch ran");
    assert!(!refused.encode().contains("inside marker"));
    assert!(!refused.encode().contains("outside marker"));
    assert_eq!(fixture.finish().len(), 2);
}
