use super::*;
use crate::redact::Redactor;
use crate::test_support::{Directory, execute_args};
use crate::tools::Tools;

// The root exits at once; the descendant keeps the boundary alive.
const HEARTBEAT: &[&str] = &["heartbeat", "out:ready\n"];

fn tools(directory: &Directory, redactor: Redactor) -> Tools {
    let mut tools = Tools::new(directory.path()).unwrap();
    tools.configure_output(directory.path().join("logs"), redactor);
    tools
}

fn exec(tools: &Tools, steps: &[&str], extra: &[(&str, Value)]) -> Value {
    let mut arguments = execute_args(steps);
    if let Value::Object(fields) = &mut arguments {
        for (key, value) in extra {
            fields.insert((*key).into(), value.clone());
        }
    }
    tools.execute("execute", &arguments.encode())
}

fn start(tools: &Tools, steps: &[&str]) -> (String, Value) {
    let result = exec(tools, steps, &[("wait_ms", Value::number(0))]);
    let id = text(&result, "process_id");
    assert!(id.starts_with("process-"), "{result:?}");
    (id, result)
}

fn process(tools: &Tools, action: &str, id: &str, wait: Option<usize>) -> Value {
    process_with(tools, action, id, wait, &Cancellation::default())
}

fn process_with(
    tools: &Tools,
    action: &str,
    id: &str,
    wait: Option<usize>,
    cancellation: &Cancellation,
) -> Value {
    let mut arguments = Value::object([
        ("action", Value::string(action)),
        ("process_id", Value::string(id)),
    ]);
    if let (Some(wait), Value::Object(fields)) = (wait, &mut arguments) {
        fields.insert("wait_ms".into(), Value::number(wait));
    }
    tools.execute_with_cancel("process", &arguments.encode(), cancellation)
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{key} missing from {value:?}"))
        .into()
}

fn number(value: &Value, key: &str) -> usize {
    value
        .get(key)
        .and_then(Value::as_usize)
        .unwrap_or_else(|| panic!("{key} missing from {value:?}"))
}

fn stream<'a>(value: &'a Value, name: &str) -> &'a Value {
    value
        .get(name)
        .unwrap_or_else(|| panic!("{name} missing from {value:?}"))
}

fn stream_head(value: &Value, name: &str) -> String {
    text(stream(value, name), "head")
}

fn stream_ref(value: &Value, name: &str) -> String {
    text(stream(value, name), "reference")
}

fn stream_next(value: &Value, name: &str) -> usize {
    number(stream(value, name), "next")
}

fn release(directory: &Directory, gate: &str) {
    std::fs::write(directory.path().join(gate), "").unwrap();
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "condition timed out"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn heartbeat_stopped(directory: &Directory) -> bool {
    let size = || {
        std::fs::metadata(directory.path().join("heartbeat")).map_or(0, |metadata| metadata.len())
    };
    let before = size();
    thread::sleep(Duration::from_millis(400));
    before == size()
}

#[test]
fn a_running_process_returns_control_and_later_reports_all_output_and_its_exit() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (id, first) = start(&tools, &["out:first\n", "wait:go", "out:last\n", "exit:3"]);
    assert_eq!(text(&first, "status"), "running");
    assert!(first.get("root_exit_code").is_none(), "{first:?}");
    // Another tool runs while the process remains alive.
    let write = tools.execute(
        "write",
        &Value::object([
            ("path", Value::string("go")),
            ("content", Value::string("")),
        ])
        .encode(),
    );
    assert!(write.get("error").is_none(), "{write:?}");
    let last = process(&tools, "poll", &id, Some(10_000));
    assert_eq!(text(&last, "status"), "completed");
    assert_eq!(number(&last, "root_exit_code"), 3);
    assert_eq!(
        stream_head(&first, "stdout") + &stream_head(&last, "stdout"),
        "first\nlast\n"
    );
    assert_eq!(stream_next(&last, "stdout"), 11);
    assert_eq!(number(stream(&last, "stdout"), "stored_bytes"), 11);
    assert_eq!(
        stream(&last, "stdout").get("final"),
        Some(&Value::Bool(true))
    );
    let reread = tools.execute(
        "read",
        &Value::object([("path", Value::string(stream_ref(&last, "stdout")))]).encode(),
    );
    assert!(text(&reread, "content").contains("first"), "{reread:?}");
    // A finished process stays inspectable without repeating delivered output.
    let again = process(&tools, "poll", &id, None);
    assert_eq!(text(&again, "status"), "completed");
    assert_eq!(stream_head(&again, "stdout"), "");
    assert_eq!(number(&again, "root_exit_code"), 3);
}

#[test]
fn output_between_polls_and_immediately_before_exit_is_retained() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (id, first) = start(
        &tools,
        &[
            "out:a\n", "wait:one", "err:b\n", "out:b\n", "wait:two", "out:c",
        ],
    );
    let mut stdout = stream_head(&first, "stdout");
    let mut stderr = stream_head(&first, "stderr");
    release(&directory, "one");
    wait_for(|| {
        let middle = process(&tools, "poll", &id, None);
        assert_eq!(text(&middle, "status"), "running");
        stdout += &stream_head(&middle, "stdout");
        stderr += &stream_head(&middle, "stderr");
        stdout == "a\nb\n" && stderr == "b\n"
    });
    release(&directory, "two");
    // The process exits between polls; its final output remains readable.
    wait_for(|| {
        let listed = tools.processes.list(&Redactor::empty());
        listed
            .get("processes")
            .and_then(Value::as_array)
            .and_then(|processes| {
                processes.iter().find(|process| {
                    process.get("process_id").and_then(Value::as_str) == Some(id.as_str())
                })
            })
            .and_then(|process| process.get("status"))
            .and_then(Value::as_str)
            == Some("completed")
    });
    let last = process(&tools, "poll", &id, None);
    assert_eq!(text(&last, "status"), "completed");
    assert_eq!(stdout + &stream_head(&last, "stdout"), "a\nb\nc");
    assert_eq!(stream_head(&last, "stderr"), "");
}

#[test]
fn multiple_processes_are_independently_addressable() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (one, _) = start(&tools, &["wait:first", "out:one"]);
    let (two, _) = start(&tools, &["wait:second", "out:two"]);
    assert_ne!(one, two);
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    let processes = listed.get("processes").and_then(Value::as_array).unwrap();
    assert_eq!(processes.len(), 2);
    assert!(
        processes
            .iter()
            .all(|process| text(process, "status") == "running")
    );
    let stopped = process(&tools, "stop", &one, None);
    assert_eq!(text(&stopped, "status"), "cancelled");
    assert!(stopped.get("root_exit_code").is_none());
    release(&directory, "second");
    let finished = process(&tools, "poll", &two, Some(10_000));
    assert_eq!(text(&finished, "status"), "completed");
    assert_eq!(stream_head(&finished, "stdout"), "two");
    assert_eq!(
        text(&process(&tools, "poll", &one, None), "status"),
        "cancelled"
    );
}

#[test]
fn wait_expiry_keeps_the_process_running() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let started = Instant::now();
    let waited = exec(&tools, &["wait:never"], &[("wait_ms", Value::number(300))]);
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert_eq!(text(&waited, "status"), "running");
    let id = text(&waited, "process_id");
    thread::sleep(Duration::from_millis(250));
    assert_eq!(
        text(&process(&tools, "poll", &id, None), "status"),
        "running"
    );
    let stopped = process(&tools, "stop", &id, None);
    assert_eq!(text(&stopped, "status"), "cancelled");
}

#[test]
fn cancelling_a_wait_preserves_the_process() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let cancellation = Cancellation::default();
    let started = Instant::now();
    let launched = thread::scope(|scope| {
        // Interrupt only the wait: the process is registered once launched.
        scope.spawn(|| {
            wait_for(|| !tools.processes.scope().entries.lock().unwrap().is_empty());
            thread::sleep(Duration::from_millis(100));
            cancellation.cancel();
        });
        let mut arguments = execute_args(&["wait:go", "out:done"]);
        if let Value::Object(fields) = &mut arguments {
            fields.insert("wait_ms".into(), Value::number(30_000));
        }
        tools.execute_with_cancel("execute", &arguments.encode(), &cancellation)
    });
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(launched.get("wait_cancelled"), Some(&Value::Bool(true)));
    assert_eq!(text(&launched, "status"), "running");
    let id = text(&launched, "process_id");
    let polled = process_with(&tools, "poll", &id, Some(30_000), &cancellation);
    assert_eq!(polled.get("wait_cancelled"), Some(&Value::Bool(true)));
    assert_eq!(text(&polled, "status"), "running");
    release(&directory, "go");
    let finished = process(&tools, "poll", &id, Some(10_000));
    assert_eq!(text(&finished, "status"), "completed");
    assert_eq!(stream_head(&finished, "stdout"), "done");
}

#[test]
fn launch_cancelled_before_start_reports_that_nothing_ran() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let cancellation = Cancellation::default();
    cancellation.cancel();
    let mut arguments = execute_args(&["write:marker:ran"]);
    if let Value::Object(fields) = &mut arguments {
        fields.insert("wait_ms".into(), Value::number(0));
    }
    let result = tools.execute_with_cancel("execute", &arguments.encode(), &cancellation);
    assert_eq!(text(&result, "error"), "Operation cancelled");
    assert!(!directory.path().join("marker").exists());
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    assert_eq!(
        listed
            .get("processes")
            .and_then(Value::as_array)
            .map(<[_]>::len),
        Some(0)
    );
}

#[test]
fn stop_terminates_descendants() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (id, _) = start(&tools, HEARTBEAT);
    wait_for(|| directory.path().join("heartbeat").exists());
    assert_eq!(
        text(&process(&tools, "poll", &id, Some(200)), "status"),
        "running"
    );
    let stopped = process(&tools, "stop", &id, None);
    assert_eq!(text(&stopped, "status"), "cancelled", "{stopped:?}");
    assert!(heartbeat_stopped(&directory));
}

#[test]
fn conversation_and_application_cleanup_terminate_descendants() {
    for drop_tools in [false, true] {
        let directory = Directory::new();
        let tools = tools(&directory, Redactor::empty());
        let (id, _) = start(&tools, HEARTBEAT);
        wait_for(|| directory.path().join("heartbeat").exists());
        if drop_tools {
            drop(tools);
            assert!(heartbeat_stopped(&directory));
            continue;
        }
        tools.stop_processes();
        assert!(heartbeat_stopped(&directory));
        // The ended conversation's ID never addresses a later process.
        let stale = process(&tools, "poll", &id, None);
        assert!(
            text(&stale, "error").contains("never restarted"),
            "{stale:?}"
        );
        let (next, _) = start(&tools, &[]);
        assert_ne!(next, id);
    }
}

#[test]
fn finished_and_unknown_references_behave_predictably() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let finished = exec(&tools, &["out:done"], &[("wait_ms", Value::number(10_000))]);
    assert_eq!(text(&finished, "status"), "completed");
    assert_eq!(number(&finished, "root_exit_code"), 0);
    let id = text(&finished, "process_id");
    let stopped = process(&tools, "stop", &id, None);
    assert_eq!(text(&stopped, "status"), "completed");
    assert_eq!(stream_head(&stopped, "stdout"), "");
    let unknown = process(&tools, "poll", "process-1-2-3", None);
    assert!(text(&unknown, "error").contains("process-1-2-3"));
    let invalid = tools.execute("process", r#"{"action":"restart","process_id":"x"}"#);
    assert!(text(&invalid, "error").contains("list, poll or stop"));
    let negative = exec(&tools, &[], &[("wait_ms", Value::number(-1))]);
    assert!(text(&negative, "error").contains("wait_ms"));
}

#[test]
fn live_reads_mask_credentials_split_across_chunks() {
    let directory = Directory::new();
    let secret = "fixture-secret-value";
    let tools = tools(&directory, Redactor::new(secret.into()));
    let (id, first) = start(
        &tools,
        &["out:ready fixture-sec", "wait:go", "out:ret-value done"],
    );
    let mut stdout = stream_head(&first, "stdout");
    wait_for(|| {
        stdout += &stream_head(&process(&tools, "poll", &id, None), "stdout");
        stdout == "ready "
    });
    release(&directory, "go");
    let last = process(&tools, "poll", &id, Some(10_000));
    stdout += &stream_head(&last, "stdout");
    assert_eq!(stdout, "ready [redacted] done");
    let saved =
        std::fs::read_to_string(tools.outputs.resolve(&stream_ref(&last, "stdout")).unwrap());
    assert_eq!(saved.unwrap(), "ready [redacted] done");
}

fn saved_entry(directory: &Directory, state: State) -> Entry {
    Entry {
        id: "process-fixture".into(),
        command: "fixture".into(),
        streams: ["stdout", "stderr"].map(|name| Stream {
            reference: name.into(),
            path: directory.path().join(name),
        }),
        stop: Cancellation::default(),
        state: Mutex::new(state),
        changed: Condvar::new(),
        monitor: Mutex::new(None),
        started: Instant::now(),
        scope: Weak::new(),
        watch: crate::process::Watch::default(),
    }
}

#[test]
fn unconfirmed_cleanup_does_not_claim_output_is_final() {
    let directory = Directory::new();
    let error = crate::process::RunError::from("output capture remains active".to_owned());
    let entry = saved_entry(
        &directory,
        State {
            outcome: Some(Outcome::from(Err(error))),
            waiters: 1,
            ..State::default()
        },
    );
    std::fs::write(&entry.streams[0].path, b"partial\xc3").unwrap();
    std::fs::write(&entry.streams[1].path, "").unwrap();
    let result = entry.observe(WaitEnd::Elapsed).unwrap();
    assert_eq!(text(&result, "status"), "unknown");
    assert_eq!(
        stream(&result, "stdout").get("final"),
        Some(&Value::Bool(false))
    );
    assert_eq!(stream_head(&result, "stdout"), "partial");
    assert!(entry.state.lock().unwrap().reported);
}

#[test]
fn a_failed_stream_read_preserves_both_output_cursors() {
    let directory = Directory::new();
    let entry = saved_entry(
        &directory,
        State {
            outcome: Some(Outcome {
                status: "completed",
                exit_code: Some(0),
                error: None,
                root: None,
            }),
            waiters: 2,
            ..State::default()
        },
    );
    std::fs::write(&entry.streams[0].path, "unread stdout").unwrap();
    assert!(
        entry
            .observe(WaitEnd::Elapsed)
            .unwrap_err()
            .contains("saved stderr")
    );
    std::fs::write(&entry.streams[1].path, "unread stderr").unwrap();
    let recovered = entry.observe(WaitEnd::Elapsed).unwrap();
    assert_eq!(stream_head(&recovered, "stdout"), "unread stdout");
    assert_eq!(stream_head(&recovered, "stderr"), "unread stderr");
    assert_eq!(stream_next(&recovered, "stdout"), 13);
    assert_eq!(stream_next(&recovered, "stderr"), 13);
}

#[test]
fn foreground_execute_without_wait_returns_unified_observation() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let result = exec(&tools, &["out:out", "exit:4"], &[]);
    assert!(result.get("process_id").is_some());
    assert_eq!(text(&result, "status"), "completed");
    assert_eq!(number(&result, "root_exit_code"), 4);
    assert_eq!(stream_head(&result, "stdout"), "out");
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    let processes = listed.get("processes").and_then(Value::as_array).unwrap();
    assert_eq!(processes.len(), 1);
    assert_eq!(text(&processes[0], "status"), "completed");
}

mod lifecycle_tests;
mod observer_tests;
mod root_tests;
mod wait_tests;
