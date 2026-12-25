use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::fs;

fn fixture_agent(project: &Directory, home: &Directory, fixture: &HttpFixture) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn write(id: &str, path: &str) -> Value {
    tool_call(
        id,
        "write",
        Value::object([
            ("path", Value::string(path)),
            ("content", Value::string(id)),
            ("execution", Value::string("parallel")),
        ]),
    )
}

fn results(agent: &Agent) -> Vec<(String, Value)> {
    agent
        .messages
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|message| {
            (
                message
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap()
                    .into(),
                crate::json::parse(message.get("content").and_then(Value::as_str).unwrap())
                    .unwrap(),
            )
        })
        .collect()
}

#[test]
fn masking_a_result_key_cannot_turn_a_failed_wave_into_success() {
    let project = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    agent.redactor.add_secret("error".into());
    fs::create_dir(project.path().join("dir")).unwrap();
    let write = |path: &str, policy: &str| ToolCall {
        id: path.into(),
        name: "write".into(),
        arguments: Value::object([
            ("path", Value::string(path)),
            ("content", Value::string("error")),
            ("execution", Value::string(policy)),
        ])
        .encode(),
    };
    let calls = [
        write("dir", "parallel"),
        write("ok", "parallel"),
        write("blocked", "after_success"),
    ];
    agent
        .execute_calls(&calls, &mut |event| {
            match event {
                Event::ToolStarted { arguments, .. } => {
                    assert!(!arguments.encode().contains("error"))
                }
                Event::ToolFinished { result, .. } => assert!(!result.encode().contains("error")),
                _ => (),
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(project.path().join("ok")).unwrap(),
        "error"
    );
    assert!(!project.path().join("blocked").exists());
    let receipts = results(&agent);
    assert!(receipts[0].1.get("[redacted]").is_some());
    assert_eq!(
        receipts[2].1.get("outcome"),
        Some(&Value::string("not_executed"))
    );
    let messages = agent.messages.lock().unwrap();
    let failed = messages
        .iter()
        .find(|m| m.get("tool_call_id").and_then(Value::as_str) == Some("dir"))
        .unwrap();
    assert_eq!(failed.get("is_error"), Some(&Value::Bool(true)));
}

#[test]
fn one_operation_failure_does_not_undo_or_cancel_an_independent_success() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    write("good", "good.txt"),
                    tool_call(
                        "bad",
                        "edit",
                        Value::object([
                            ("path", Value::string("absent.txt")),
                            (
                                "edits",
                                Value::Array(vec![Value::object([
                                    ("old_text", Value::string("old")),
                                    ("new_text", Value::string("new")),
                                ])]),
                            ),
                            ("execution", Value::string("parallel")),
                        ]),
                    ),
                    tool_call(
                        "check",
                        "read",
                        Value::object([
                            ("path", Value::string("good.txt")),
                            ("execution", Value::string("serial")),
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion("Partial success was inspected", vec![])),
    ]);
    let mut agent = fixture_agent(&project, &home, &fixture);
    agent
        .run_turn(
            "Run independent changes and inspect their outcomes",
            &mut |_| Ok(()),
        )
        .unwrap();
    let receipts = results(&agent);
    assert!(receipts[0].1.get("bytes_written").is_some());
    assert!(receipts[1].1.get("error").is_some());
    assert!(receipts[2].1.encode().contains("good"));
    assert_eq!(
        fs::read_to_string(project.path().join("good.txt")).unwrap(),
        "good"
    );
    assert!(!project.path().join("absent.txt").exists());
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn declared_groups_run_at_most_four_calls_before_starting_the_next_wave() {
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                (0..6)
                    .map(|index| write(&format!("write-{index}"), &format!("{index}.txt")))
                    .collect(),
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    let mut active = 0;
    let mut maximum = 0;
    let mut finished = 0;
    let mut started = Vec::new();
    agent
        .run_turn("Write six independent files", &mut |event| {
            match event {
                Event::ToolStarted { id, .. } => {
                    if id == "write-4" {
                        assert_eq!(finished, 4);
                    }
                    active += 1;
                    maximum = maximum.max(active);
                    started.push(id);
                }
                Event::ToolFinished { .. } => {
                    active -= 1;
                    finished += 1;
                }
                _ => (),
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(maximum, 4);
    assert_eq!(active, 0);
    assert_eq!(
        started,
        (0..6)
            .map(|index| format!("write-{index}"))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        results(&agent).iter().map(|(id, _)| id).collect::<Vec<_>>(),
        started.iter().collect::<Vec<_>>()
    );
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn cancellation_keeps_a_durable_fast_result_and_never_starts_the_dependent_call() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("slow.txt"), "before").unwrap();
    fs::write(project.path().join("fast.txt"), "before").unwrap();
    let fixture = HttpFixture::new(vec![(
        200,
        completion(
            "",
            vec![
                super::tests::command(
                    "slow",
                    "printf started > ready-slow; sleep 3; printf too-late > slow.txt",
                ),
                super::tests::command(
                    "fast",
                    "for ((n=0;n<200;n++)); do if test -e ready-slow; then printf completed > fast.txt; exit 0; fi; sleep 0.01; done; exit 73",
                ),
                tool_call(
                    "later",
                    "write",
                    Value::object([
                        ("path", Value::string("later.txt")),
                        ("content", Value::string("not allowed to start")),
                    ]),
                ),
            ],
        ),
    )]);
    let mut agent = fixture_agent(&project, &home, &fixture);
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    let handle = agent.sessions().unwrap();
    let cancellation = agent.cancellation();
    let mut finished = Vec::new();
    let mut observed_durable = false;
    let error = agent
        .run_turn(
            "Run independent commands then dependent work",
            &mut |event| {
                if let Event::ToolFinished { id, .. } = event {
                    if id == "fast" {
                        let disk = handle.store().fixture_load(&handle.id()).unwrap();
                        assert_eq!(disk.pending.batch, ["slow", "fast"]);
                        assert_eq!(disk.pending.completed.len(), 1);
                        assert_eq!(
                            disk.pending.completed[0].get("id").and_then(Value::as_str),
                            Some("fast")
                        );
                        assert_eq!(
                            disk.pending.completed[0]
                                .get("result")
                                .unwrap()
                                .get("exit_code"),
                            Some(&Value::number(0))
                        );
                        observed_durable = true;
                        cancellation.cancel();
                    }
                    finished.push(id);
                }
                Ok(())
            },
        )
        .unwrap_err();
    assert!(error.contains("cancelled"));
    assert!(observed_durable);
    assert_eq!(finished, ["fast", "slow"]);
    assert_eq!(
        fs::read_to_string(project.path().join("fast.txt")).unwrap(),
        "completed"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("slow.txt")).unwrap(),
        "before"
    );
    assert!(!project.path().join("later.txt").exists());
    let receipts = results(&agent);
    assert_eq!(
        receipts
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["slow", "fast", "later"]
    );
    assert_eq!(receipts[0].1.get("cancelled"), Some(&Value::Bool(true)));
    assert_eq!(receipts[1].1.get("exit_code"), Some(&Value::number(0)));
    assert_eq!(
        receipts[2].1.get("outcome").and_then(Value::as_str),
        Some("not_executed")
    );
    assert!(!handle.snapshot().pending.active);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn cancellation_on_start_stops_a_declared_wave_or_its_singleton_tail() {
    for stop in [4, 0] {
        let project = Directory::new();
        let home = Directory::new();
        let calls = (0..5)
            .map(|index| write(&index.to_string(), &format!("{index}.txt")))
            .collect();
        let fixture = HttpFixture::new(vec![(200, completion("", calls))]);
        let mut agent = fixture_agent(&project, &home, &fixture);
        let cancellation = agent.cancellation();
        let mut started = 0;
        let error = agent
            .run_turn("Write five independent files", &mut |event| {
                if let Event::ToolStarted { id, .. } = event {
                    if id == stop.to_string() {
                        cancellation.cancel();
                    }
                    started += 1;
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error, "Operation cancelled");
        assert_eq!(started, stop + 1);
        let receipts = results(&agent);
        assert_eq!(receipts.len(), 5);
        for (index, (_, result)) in receipts.iter().enumerate() {
            assert_eq!(
                project.path().join(format!("{index}.txt")).exists(),
                index < stop
            );
            if index >= stop {
                assert_eq!(
                    result.get("outcome").and_then(Value::as_str),
                    Some("not_executed")
                );
            }
        }
        assert_eq!(fixture.finish().len(), 1);
    }
}

#[test]
fn a_display_failure_preserves_returned_effects_and_prevents_later_operations() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        completion(
            "",
            vec![
                write("first", "first.txt"),
                write("second", "second.txt"),
                tool_call(
                    "later",
                    "write",
                    Value::object([
                        ("path", Value::string("later.txt")),
                        ("content", Value::string("never")),
                    ]),
                ),
            ],
        ),
    )]);
    let mut agent = fixture_agent(&project, &home, &fixture);
    let mut finishes = 0;
    let error = agent
        .run_turn("Run independent operations", &mut |event| {
            if matches!(event, Event::ToolFinished { .. }) {
                finishes += 1;
                Err("display failed".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert_eq!(error, "display failed");
    assert_eq!(finishes, 1, "do not reuse the failed display");
    // Both receipts must be durable even before the final history checkpoint.
    let handle = agent.sessions().unwrap();
    let journal = fs::read_to_string(handle.store().fixture_journal(&handle.id())).unwrap();
    let checkpoints: Vec<_> = journal
        .lines()
        .filter_map(|line| {
            let record = crate::json::parse(line).unwrap();
            let completed = record
                .get("state")?
                .get("pending")?
                .get("completed")?
                .as_array()?;
            (!completed.is_empty()).then_some(completed.len())
        })
        .collect();
    assert_eq!(checkpoints, [1, 2]);
    assert!(!project.path().join("later.txt").exists());
    let receipts = results(&agent);
    assert_eq!(receipts.len(), 3);
    for (id, result) in &receipts[..2] {
        if result.get("bytes_written").is_some() {
            assert_eq!(
                fs::read_to_string(project.path().join(format!("{id}.txt"))).unwrap(),
                *id
            );
        } else {
            assert!(result.get("error").is_some());
        }
    }
    assert_eq!(
        receipts[2].1.get("outcome").and_then(Value::as_str),
        Some("not_executed")
    );
    assert!(!agent.sessions().unwrap().snapshot().pending.active);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn an_unsaved_write_outcome_recovers_as_unknown_without_replaying_the_effect() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        completion(
            "",
            vec![
                write("first", "first.txt"),
                write("second", "second.txt"),
                tool_call(
                    "later",
                    "write",
                    Value::object([
                        ("path", Value::string("later.txt")),
                        ("content", Value::string("never")),
                    ]),
                ),
            ],
        ),
    )]);
    let mut agent = fixture_agent(&project, &home, &fixture);
    agent.prepare_turn("Run independent writes").unwrap();
    let handle = agent.sessions().unwrap();
    let store = handle.store();
    let id = handle.id();
    let journal = store.fixture_journal(&id);
    let original = fs::metadata(&journal).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    let mut finishes = 0;
    let error = agent.run_turn("Run independent writes", &mut |event| {
        match event {
            Event::ToolStarted { id, .. } if id == "second" => {
                fs::set_permissions(&journal, readonly.clone()).unwrap()
            }
            Event::ToolFinished { .. } => finishes += 1,
            _ => (),
        }
        Ok(())
    });
    assert!(error.is_err());
    assert_eq!(
        finishes, 0,
        "an unsaved outcome must not be announced as complete"
    );
    let before = ["first.txt", "second.txt"].map(|path| fs::read(project.path().join(path)).ok());
    assert!(
        before.iter().any(Option::is_some),
        "at least one worker must have written before its result save failed"
    );
    assert!(!project.path().join("later.txt").exists());
    drop(agent);
    drop(handle);
    fs::set_permissions(&journal, original).unwrap();
    let (recovered, _) =
        crate::sessions::Handle::open(store, &id, crate::redact::Redactor::empty()).unwrap();
    let saved = recovered.snapshot();
    let outcomes = saved
        .messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|message| {
            crate::json::parse(message.get("content").and_then(Value::as_str).unwrap()).unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        outcomes
            .iter()
            .map(|result| result.get("outcome").and_then(Value::as_str))
            .collect::<Vec<_>>(),
        [Some("unknown"), Some("unknown"), Some("not_executed")]
    );
    assert_eq!(
        before,
        ["first.txt", "second.txt"].map(|path| fs::read(project.path().join(path)).ok())
    );
    assert!(!project.path().join("later.txt").exists());
    assert_eq!(fixture.finish().len(), 1);
}
