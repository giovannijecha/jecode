use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    json::parse,
    test_support::{Directory, HttpFixture, completion, tool_call},
};

#[test]
fn review_and_close_keeps_claims_distinct_from_observed_work_without_git() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "edit1",
                    "write",
                    parse(r#"{"path":"notes.txt","content":"first"}"#).unwrap(),
                )],
            ),
        ),
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "shell1",
                    "execute",
                    crate::test_support::execute_args(&["write:other.txt:second\n"]),
                )],
            ),
        ),
        (
            200,
            completion(
                r#"Reported files: ["other.txt","other.txt","claim.txt"]"#,
                vec![],
            ),
        ),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.agent_tool(&super::tests::create()).unwrap();
    let observer = parent.collaboration();
    observer
        .wait(Some("a1"), Duration::from_secs(10), &parent.cancellation)
        .unwrap();
    let run = |text| parent.agent_tool(&parse(text).unwrap());
    let record = run(r#"{"action":"inspect","id":"a1"}"#).unwrap();
    assert_eq!(
        record.get("recorded_edits"),
        Some(&parse(r#"["notes.txt"]"#).unwrap())
    );
    assert_eq!(
        record.get("reported_files"),
        Some(&parse(r#"["other.txt","claim.txt"]"#).unwrap())
    );
    let checks = record
        .get("executed_checks")
        .and_then(Value::as_array)
        .unwrap();
    assert_eq!(checks.len(), 1);
    let check = checks[0].as_str().unwrap();
    assert!(
        check.starts_with("execute ") && check.ends_with(" → exit 0"),
        "{check}"
    );
    assert!(record.get("workspace").is_none());
    assert_eq!(
        std::fs::read_to_string(project.path().join("notes.txt")).unwrap(),
        "first"
    );
    assert!(project.path().join("other.txt").is_file());
    assert!(!project.path().join("claim.txt").exists());
    assert!(!project.path().join(".git").exists());
    assert!(run(r#"{"action":"diff","id":"a1","path":"claim.txt"}"#).is_err());
    for input in [
        r#"{"action":"review","id":"a1","report_version":2,"note":"Wrong version","close":true}"#,
        r#"{"action":"review","id":"a1","report_version":1,"note":" ","close":true}"#,
        r#"{"action":"review","id":"a1","report_version":1,"note":"Check","close":"true"}"#,
    ] {
        assert!(run(input).is_err());
    }
    assert_eq!(
        observer.snapshot()[0].get("reviewed"),
        Some(&Value::Bool(false))
    );
    let reviewed = run(r#"{"action":"review","id":"a1","report_version":1,"note":"Verified both files","close":true}"#).unwrap();
    assert_eq!(reviewed.get("closed"), Some(&Value::Bool(true)));
    assert!(observer.snapshot().is_empty());
    let archive = parent.archive();
    let events = archive.events.lock().unwrap();
    let kinds: Vec<_> = events
        .iter()
        .filter_map(|event| event.get("kind")?.as_str())
        .collect();
    assert!(kinds.ends_with(&["reviewed", "closed"]));
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn inspect_cannot_interrupt_a_queued_assignment() {
    let home = Directory::new();
    let project = Directory::new();
    let mut parent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Inspect).unwrap();
    let observer = parent.collaboration();
    observer
        .create(
            project.path(),
            Spec {
                title: "Queued".into(),
                instructions: "Inspect".into(),
                context: String::new(),
            },
            |root| parent.new_child(root),
        )
        .unwrap();
    for action in ["stop", "close"] {
        let result = parent
            .agent_tool(&super::recovery_tests::action(action))
            .unwrap();
        assert_eq!(result.get("outcome"), Some(&Value::string("unavailable")));
    }
    assert_eq!(observer.slot_stats().1, ["a1"]);
    observer.abort_created(&["a1".into()]);
}

#[test]
fn inspect_refusals_are_not_executed_checks_and_report_paths_are_masked_after_decoding() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "denied",
                    "execute",
                    crate::test_support::execute_args(&["write:unwanted:unsafe"]),
                )],
            ),
        ),
        (
            200,
            completion(r#"Reported files: ["fixture\u002dprivate.txt"]"#, vec![]),
        ),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    parent.modes().set(crate::mode::Mode::Inspect).unwrap();
    parent.redactor().add_secret("fixture-private".into());
    parent.agent_tool(&super::tests::create()).unwrap();
    let wait = parse(r#"{"action":"wait","id":"a1","timeout_ms":10000}"#).unwrap();
    let result = parent.agent_tool(&wait).unwrap();
    let record = &result.get("records").unwrap().as_array().unwrap()[0];
    assert_eq!(record.get("state"), Some(&Value::string("returned")));
    assert!(!project.path().join("unwanted").exists());
    assert_eq!(record.get("executed_checks"), Some(&Value::Array(vec![])));
    assert_eq!(
        record.get("reported_files"),
        Some(&parse(r#"["[redacted].txt"]"#).unwrap())
    );
    assert!(!result.encode().contains("fixture-private"));
    assert_eq!(fixture.finish().len(), 2);
}
