//! A root that exits while its descendants keep the supervised boundary open.
use super::*;

// The root exits with 7 at once; the background child is a descendant.
const LONG_CHILD: &[&str] = &["heartbeat", "out:ready\n", "exit:7"];

fn assert_root_notice(value: &Value) {
    let root = value
        .get("root_process")
        .unwrap_or_else(|| panic!("root_process missing from {value:?}"));
    assert_eq!(root.get("exit_code"), Some(&Value::number(7)), "{value:?}");
    assert_eq!(text(root, "status"), "exited");
    assert!(
        root.get("pid")
            .and_then(Value::as_usize)
            .is_some_and(|pid| pid > 0)
    );
}

#[test]
fn a_launch_reports_its_root_exit_while_descendants_keep_running() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let started = Instant::now();
    // Foreground: no wait_ms, so the call would otherwise hold for the default wait.
    let first = exec(&tools, LONG_CHILD, &[]);
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "the root's exit must end the launch wait: {:?}",
        started.elapsed()
    );
    assert_eq!(text(&first, "status"), "running", "{first:?}");
    assert_eq!(
        first.get("root_exit_code"),
        Some(&Value::number(7)),
        "{first:?}"
    );
    assert!(stream_head(&first, "stdout").contains("ready"));
    let id = text(&first, "process_id");

    // The facts stay visible to later observation while the tree runs.
    let poll = process(&tools, "poll", &id, Some(0));
    assert_eq!(text(&poll, "status"), "running");
    assert_eq!(poll.get("root_exit_code"), Some(&Value::number(7)));
    let listed = tools.execute(
        "process",
        &Value::object([("action", Value::string("list"))]).encode(),
    );
    let entry = &listed.get("processes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(entry.get("root_exit_code"), Some(&Value::number(7)));

    // Ownership is unchanged: stop still ends the descendants.
    let stopped = process(&tools, "stop", &id, None);
    assert_eq!(text(&stopped, "status"), "cancelled", "{stopped:?}");
    assert_eq!(stopped.get("root_exit_code"), Some(&Value::number(7)));
    assert!(heartbeat_stopped(&directory), "descendant survived stop");
}

#[test]
fn a_root_exit_without_a_code_is_visible_to_poll_and_list() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    // Simulate a Unix signal while a descendant still holds the output open.
    let entry = saved_entry(
        &directory,
        State {
            root: Some(crate::process::RootExit {
                pid: 42,
                exit_code: None,
                elapsed: Duration::from_secs(1),
                remaining: None,
            }),
            ..State::default()
        },
    );
    for stream in &entry.streams {
        std::fs::write(&stream.path, "").unwrap();
    }
    let id = entry.id.clone();
    tools.processes.scope().adopt(Arc::new(entry));
    let poll = process(&tools, "poll", &id, None);
    let list = tools.execute("process", r#"{"action":"list"}"#);
    let listed = &list.get("processes").unwrap().as_array().unwrap()[0];
    for result in [&poll, listed] {
        assert_eq!(text(result, "status"), "running");
        let root = result.get("root_process").expect("root exit not reported");
        assert_eq!(text(root, "status"), "exited");
        assert_eq!(root.get("exit_code"), Some(&Value::Null));
    }
}

#[test]
fn a_short_lived_descendant_still_gives_an_ordinary_final_result() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let result = exec(
        &tools,
        &["short-child:100:child done\n", "out:root done\n", "exit:7"],
        &[],
    );
    assert_eq!(text(&result, "status"), "completed", "{result:?}");
    assert_eq!(
        result.get("root_exit_code"),
        Some(&Value::number(7)),
        "{result:?}"
    );
    assert!(
        stream_head(&result, "stdout").contains("child done"),
        "{result:?}"
    );
}

#[test]
fn a_poll_ends_when_the_root_exits_during_it() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (id, first) = start(&tools, &["wait:go", "heartbeat", "exit:7"]);
    assert!(first.get("root_exit_code").is_none(), "{first:?}");
    release(&directory, "go");
    let started = Instant::now();
    let poll = process(&tools, "poll", &id, Some(30_000));
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(text(&poll, "status"), "running", "{poll:?}");
    assert_eq!(poll.get("root_exit_code"), Some(&Value::number(7)));
    // A later wait knows the root already ended and waits for the tree.
    let again = process(&tools, "poll", &id, Some(600));
    assert_eq!(text(&again, "status"), "running");
    process(&tools, "stop", &id, None);
    assert!(heartbeat_stopped(&directory));
}

#[test]
fn a_root_that_exits_after_the_launch_wait_gets_one_notice() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let (id, first) = start(&tools, &["wait:go", "heartbeat", "exit:7"]);
    assert!(first.get("root_exit_code").is_none());
    let observer = tools.observe_processes(Redactor::empty());
    release(&directory, "go");
    wait_for(|| tools.process_root_notice_waiting());
    let notices = tools.process_root_notices(&Redactor::empty());
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, id);
    assert_root_notice(&notices[0].value());
    assert!(notices[0].report().contains("root exited with code 7"));
    assert_eq!(observer.root_notices_since(0).1.len(), 1);
    tools.process_roots_reported(std::slice::from_ref(&id));
    assert!(!tools.process_root_notice_waiting());
    process(&tools, "stop", &id, None);
    assert!(heartbeat_stopped(&directory));
    assert!(tools.process_root_notices(&Redactor::empty()).is_empty());
}

#[test]
fn a_stop_after_the_root_exit_names_both_outcomes() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = tools.observe_processes(Redactor::empty());
    let (id, _) = start(&tools, LONG_CHILD);
    wait_for(|| tools.process_root_notice_waiting());
    observer.request_stop(&id).unwrap();
    wait_for(|| !observer.processes().unwrap()[0].active());
    let completions = tools.process_completions(&Redactor::empty());
    let completion = completions
        .iter()
        .find(|completion| completion.id == id)
        .unwrap();
    assert_eq!(completion.status, "cancelled");
    let report = completion.report();
    assert!(
        report.contains("cancelled") && report.contains("had exited with code 7"),
        "{report}"
    );
    let poll = process(&tools, "poll", &id, Some(0));
    assert_eq!(text(&poll, "status"), "cancelled");
    assert_eq!(poll.get("root_exit_code"), Some(&Value::number(7)));
    assert!(heartbeat_stopped(&directory), "descendant survived stop");
}
