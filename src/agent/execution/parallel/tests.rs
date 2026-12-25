use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{
    fs,
    io::Write,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

fn call(id: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "fixture".into(),
        arguments: "{}".into(),
    }
}

// A serial dispatch or failed spawn must fail the test, not hang at a barrier.
fn wait_for_pair() -> impl Fn() + Sync {
    let started = Mutex::new(0);
    let changed = Condvar::new();
    move || {
        let mut count = started.lock().unwrap();
        *count += 1;
        changed.notify_all();
        let (count, _) = changed
            .wait_timeout_while(count, Duration::from_secs(5), |count| *count < 2)
            .unwrap();
        assert_eq!(*count, 2);
    }
}

#[test]
fn independent_reads_overlap_and_results_keep_source_order() {
    let started = wait_for_pair();
    let results = run_workers(
        Batch::Automatic,
        &[call("first"), call("second")],
        Clock::new(),
        &|call| {
            started();
            Execution {
                result: Value::object([("id", Value::string(&call.id))]),
                change: None,
            }
        },
        |_, _, _| panic!("reads publish only after the group checkpoint"),
    );
    let ids: Vec<_> = results
        .iter()
        .map(|(outcome, _)| outcome.result.get("id").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(ids, ["first", "second"]);
}

#[test]
fn cancellation_waits_for_every_started_read() {
    let started = wait_for_pair();
    let finished = AtomicUsize::new(0);
    let cancellation = crate::cancel::Cancellation::default();
    let results = run_workers(
        Batch::Automatic,
        &[call("first"), call("second")],
        Clock::new(),
        &|call| {
            started();
            if call.id == "first" {
                cancellation.cancel();
            } else {
                cancellation.wait(Duration::from_secs(5)).unwrap_err();
            }
            finished.fetch_add(1, Ordering::SeqCst);
            Execution {
                result: Value::object([("cancelled", Value::Bool(cancellation.requested()))]),
                change: None,
            }
        },
        |_, _, _| panic!("reads publish only after the group checkpoint"),
    );
    assert_eq!(finished.load(Ordering::SeqCst), 2);
    assert!(
        results
            .iter()
            .all(|(result, _)| result.result.get("cancelled") == Some(&Value::Bool(true)))
    );
}

#[test]
fn fast_completion_reaches_controller_before_the_first_worker_finishes() {
    let started = wait_for_pair();
    let release = (Mutex::new(false), Condvar::new());
    let mut order = Vec::new();
    let results = run_workers(
        Batch::Declared,
        &[call("slow"), call("fast")],
        Clock::new(),
        &|call| {
            started();
            if call.id == "slow" {
                let (released, timeout) = release
                    .1
                    .wait_timeout_while(
                        release.0.lock().unwrap(),
                        Duration::from_secs(5),
                        |released| !*released,
                    )
                    .unwrap();
                assert!(!timeout.timed_out() && *released);
            }
            Execution {
                result: Value::object([("id", Value::string(&call.id))]),
                change: None,
            }
        },
        |index, result, _| {
            assert!(result.result.get("error").is_none());
            order.push(index);
            if index == 1 {
                *release.0.lock().unwrap() = true;
                release.1.notify_all();
            }
        },
    );
    assert_eq!(order, [1, 0]);
    let ids: Vec<_> = results
        .iter()
        .map(|(outcome, _)| outcome.result.get("id").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(ids, ["slow", "fast"]);
}

#[test]
fn worker_panic_after_an_effect_is_an_unknown_outcome_without_reexecution() {
    let directory = Directory::new();
    let path = directory.path().join("effect");
    let mut results = Vec::new();
    run_workers(
        Batch::Declared,
        &[call("one")],
        Clock::new(),
        &|_| {
            // An overwrite would hide an accidental retry.
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(b"once")
                .unwrap();
            panic!("fixture failure after effect");
        },
        |_, result, _| results.push(result.result.clone()),
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "once");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].get("outcome"), Some(&Value::string("unknown")));
}

#[test]
fn a_panicking_read_keeps_its_slot_and_does_not_hide_its_sibling() {
    let results = run_workers(
        Batch::Automatic,
        &[call("broken"), call("ok")],
        Clock::new(),
        &|call| {
            assert_ne!(call.id, "broken", "fixture read failure");
            Execution {
                result: Value::object([("id", Value::string(&call.id))]),
                change: None,
            }
        },
        |_, _, _| panic!("reads publish only after the group checkpoint"),
    );
    assert!(results[0].0.result.get("error").is_some());
    assert!(results[0].0.result.get("outcome").is_none());
    assert!(results[0].1.is_none());
    assert_eq!(
        results[1].0.result.get("id").and_then(Value::as_str),
        Some("ok")
    );
    assert!(results[1].1.is_some());
}

pub(super) fn command(id: &str, command: &str) -> Value {
    tool_call(
        id,
        "bash",
        Value::object([
            ("command", Value::string(command)),
            ("execution", Value::string("parallel")),
            ("timeout_seconds", Value::number(5)),
        ]),
    )
}

#[test]
fn independent_commands_overlap_and_a_dependent_read_waits_for_both() {
    let project = Directory::new();
    let home = Directory::new();
    fs::write(project.path().join("a.txt"), "old-a").unwrap();
    fs::write(project.path().join("b.txt"), "old-b").unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    command(
                        "first",
                        "printf ready > ready-a; for ((n=0;n<200;n++)); do if test -e ready-b; then printf alpha > a.txt; exit 0; fi; sleep 0.01; done; exit 71",
                    ),
                    command(
                        "second",
                        "printf ready > ready-b; for ((n=0;n<200;n++)); do if test -e ready-a; then printf beta > b.txt; exit 0; fi; sleep 0.01; done; exit 72",
                    ),
                    tool_call(
                        "dependent",
                        "read",
                        Value::object([
                            ("path", Value::string("a.txt")),
                            ("execution", Value::string("serial")),
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    agent
        .run_turn(
            "Run independent jobs, then inspect their results",
            &mut |_| Ok(()),
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(project.path().join("a.txt")).unwrap(),
        "alpha"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("b.txt")).unwrap(),
        "beta"
    );
    let messages = agent.messages.lock().unwrap();
    let receipts = messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .collect::<Vec<_>>();
    assert_eq!(
        receipts
            .iter()
            .map(|message| message.get("tool_call_id").and_then(Value::as_str).unwrap())
            .collect::<Vec<_>>(),
        ["first", "second", "dependent"]
    );
    for receipt in &receipts[..2] {
        let value =
            crate::json::parse(receipt.get("content").and_then(Value::as_str).unwrap()).unwrap();
        assert_eq!(value.get("exit_code"), Some(&Value::number(0)));
    }
    assert!(
        receipts[2]
            .get("content")
            .and_then(Value::as_str)
            .unwrap()
            .contains("alpha")
    );
    drop(messages);
    let saved = agent.sessions().unwrap().snapshot();
    assert!(
        !saved.pending.active
            && saved.pending.batch.is_empty()
            && saved.pending.completed.is_empty()
    );
    assert_eq!(fixture.finish().len(), 2);
}
