use super::*;
use std::{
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
    let results = run_workers(&[call("first"), call("second")], Clock::new(), &|call| {
        started();
        Execution {
            result: Value::object([("id", Value::string(&call.id))]),
            change: None,
        }
    });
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
    let results = run_workers(&[call("first"), call("second")], Clock::new(), &|call| {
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
    });
    assert_eq!(finished.load(Ordering::SeqCst), 2);
    assert!(
        results
            .iter()
            .all(|(result, _)| result.result.get("cancelled") == Some(&Value::Bool(true)))
    );
}

#[test]
fn a_panicking_read_keeps_its_slot_and_does_not_hide_its_sibling() {
    let results = run_workers(&[call("broken"), call("ok")], Clock::new(), &|call| {
        assert_ne!(call.id, "broken", "fixture read failure");
        Execution {
            result: Value::object([("id", Value::string(&call.id))]),
            change: None,
        }
    });
    assert!(results[0].0.result.get("error").is_some());
    assert!(results[0].0.result.get("outcome").is_none());
    assert!(results[0].1.is_none());
    assert_eq!(
        results[1].0.result.get("id").and_then(Value::as_str),
        Some("ok")
    );
    assert!(results[1].1.is_some());
}
