use super::wait_tests::{observer, only};
use super::*;
use crate::mode::Mode;

fn prefix() -> Value {
    Value::object([("prefix", Value::string("CHANGE"))])
}

fn contains() -> Value {
    Value::object([(
        "contains",
        Value::Array(vec![Value::string("error"), Value::string("failed")]),
    )])
}

// Exercise direct exec with the same portable, project-owned fixture as bash.
fn exec(tools: &Tools, script: &str, extra: &[(&str, Value)]) -> Value {
    let command = crate::shell::command(script).unwrap();
    let args = command
        .get_args()
        .map(|arg| Value::string(arg.to_string_lossy()))
        .collect();
    let fields = [
        (
            "executable",
            Value::string(command.get_program().to_string_lossy()),
        ),
        ("args", Value::Array(args)),
    ];
    tools.execute(
        "exec",
        &Value::entries(fields.into_iter().chain(extra.iter().cloned())).encode(),
    )
}

fn watch(id: &str, notify: Value) -> String {
    Value::object([
        ("action", Value::string("watch")),
        ("process_id", Value::string(id)),
        ("notify", notify),
    ])
    .encode()
}

fn assert_alerts(tools: &Tools, observer: &Observer, expected: Option<bool>) {
    let process = only(observer);
    assert_eq!(process.alerts, expected);
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    let entry = &listed.get("processes").unwrap().as_array().unwrap()[0];
    assert_eq!(text(entry, "process_id"), process.id);
    assert_eq!(entry.get("alerts"), expected.map(Value::Bool).as_ref());
}

fn wait_for_update(observer: &Observer, id: &str, message: &str) {
    wait_for(|| {
        let seen = observer.notices_since(0);
        if seen.updates.is_empty() {
            return false;
        }
        assert_eq!(seen.updates.len(), 1);
        let update = &seen.updates[0];
        assert_eq!(text(update, "type"), "process_update");
        assert_eq!(text(update, "process_id"), id);
        assert_eq!(number(update, "count"), 1);
        assert_eq!(text(update, "stdout"), message);
        true
    });
}

// The spool writes before calling the listener. A second, separately released
// write on the same stream proves the previous callback has returned.
fn flush_line(directory: &Directory, observer: &Observer, id: &str, line: &str, marker: &str) {
    let saved = || observer.read(id, 0, Window::Tail).unwrap().text;
    wait_for(|| saved().ends_with(line));
    release(directory, marker);
    wait_for(|| saved().ends_with(&format!("{marker}\n")));
}

#[test]
fn monitor_opt_in_is_validated_before_launch() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    for launch in [bash, exec] {
        let result = launch(&tools, "touch launched", &[("notify", contains())]);
        assert!(text(&result, "error").contains("notify"), "{result:?}");
    }
    observer.on_change(Arc::new(|| {}));
    for launch in [bash, exec] {
        let result = launch(
            &tools,
            "touch launched",
            &[("notify_prefix", Value::string("CHANGE"))],
        );
        assert!(
            text(&result, "error").contains("notify_prefix"),
            "{result:?}"
        );
    }
    let tty = exec(
        &tools,
        "touch launched",
        &[("tty", Value::Bool(true)), ("notify", prefix())],
    );
    assert!(text(&tty, "error").contains("notify"), "{tty:?}");
    assert!(observer.processes().unwrap().is_empty());
    assert!(!directory.path().join("launched").exists());
    assert!(!directory.path().join("logs").exists());
}

#[test]
fn watch_requires_a_non_terminal_process_started_in_the_local_ui() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    let (id, _) = start(&tools, &gate("end"));
    let refused = tools.execute("process", &watch(&id, prefix()));
    assert!(refused.get("error").is_some(), "{refused:?}");
    assert_alerts(&tools, &observer, None);
    process(&tools, "stop", &id, None);

    observer.on_change(Arc::new(|| {}));
    let tty = exec(&tools, &gate("terminal"), &[("tty", Value::Bool(true))]);
    let id = text(&tty, "process_id");
    assert!(observer.terminal_size(&id).is_some());
    let refused = tools.execute("process", &watch(&id, contains()));
    assert!(refused.get("error").is_some(), "{refused:?}");
    process(&tools, "stop", &id, None);
}

#[test]
fn inspect_cannot_attach_or_remove_a_filter() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let (id, _) = start(&tools, &gate("end"));
    let attach = watch(&id, prefix());
    let inspect = |args: &str| {
        let result = tools
            .execute_in(Mode::Inspect, "process", args, &Cancellation::default())
            .result;
        assert_eq!(text(&result, "outcome"), "unavailable");
    };
    inspect(&attach);
    assert_alerts(&tools, &observer, None);
    assert!(tools.execute("process", &attach).get("error").is_none());
    inspect(
        &Value::object([
            ("action", Value::string("unwatch")),
            ("process_id", Value::string(&id)),
        ])
        .encode(),
    );
    assert_alerts(&tools, &observer, Some(true));
    release(&directory, "end");
    assert_eq!(
        number(&process(&tools, "poll", &id, Some(10_000)), "exit_code"),
        0
    );
}

#[test]
fn contains_launch_matches_either_term_on_both_masked_streams() {
    let script =
        "echo ordinary; echo compile eRrOr; printf 'build FAILED fixture-%s\\n' secret >&2";
    let both = Value::object([
        (
            "contains",
            Value::Array(vec![Value::string("error"), Value::string("failed")]),
        ),
        ("stream", Value::string("both")),
    ]);
    for (launch, filter) in [bash, exec].into_iter().zip([contains(), both]) {
        let directory = Directory::new();
        let tools = tools(&directory, Redactor::new("fixture-secret".into()));
        let observer = observer(&tools);
        observer.on_change(Arc::new(|| {}));
        let result = launch(&tools, script, &[("notify", filter)]);
        assert_eq!(number(&result, "exit_code"), 0, "{result:?}");
        let seen = observer.notices_since(0);
        assert_eq!(seen.updates.len(), 1);
        let update = &seen.updates[0];
        assert_eq!(text(update, "type"), "process_update");
        assert_eq!(text(update, "process_id"), only(&observer).id);
        assert_eq!(text(update, "stdout_file"), text(&result, "stdout_file"));
        assert_eq!(text(update, "stderr_file"), text(&result, "stderr_file"));
        assert!(!text(update, "update_id").is_empty());
        assert_eq!(number(update, "count"), 2);
        // Independent capture threads need not deliver the streams in write order.
        let messages = text(update, "stdout");
        let mut lines: Vec<_> = messages.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["build FAILED [redacted]", "compile eRrOr"]);
        assert!(!update.encode().contains("fixture-secret"));
    }
}

#[test]
fn monitor_batches_are_scoped_masked_and_independent_of_poll_and_exit() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::new("fixture-secret".into()));
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let (other, _) = start(&tools, &format!("echo CHANGE ordinary; {}", gate("stop")));
    let command = format!(
        "{}; echo CHANGE ignored >&2; echo CHANGED skip; \
         printf 'CHANGE first\\nCHANGE fixture-'; {}; printf 'secret\\r\\nCHANGE partial'",
        gate("go"),
        gate("more")
    );
    let launched = bash(
        &tools,
        &command,
        &[("notify", prefix()), ("wait_ms", Value::number(0))],
    );
    let id = text(&launched, "process_id");
    release(&directory, "go");
    wait_for(|| {
        observer
            .read(&other, 0, Window::Tail)
            .is_ok_and(|p| p.text.contains("ordinary"))
            && observer
                .read(&id, 0, Window::Tail)
                .is_ok_and(|p| p.text.contains("first"))
    });
    release(&directory, "more");
    wait_for(|| tools.process_completion_waiting());
    let seen = observer.notices_since(0);
    assert_eq!(seen.updates.len(), 1);
    let update = &seen.updates[0];
    assert_eq!(text(update, "process_id"), id);
    assert_eq!(number(update, "count"), 2);
    assert_eq!(text(update, "stdout"), "first\n[redacted]");
    assert!(!update.encode().contains("fixture-secret"));
    assert_eq!(seen.notices.len(), 1);
    assert!(observer.notices_since(seen.cursor).updates.is_empty());
    assert!(tools.process_completion_waiting());
    let report = process(&tools, "poll", &id, None);
    assert_eq!(
        text(&report, "stdout"),
        "CHANGED skip\nCHANGE first\nCHANGE [redacted]\r\nCHANGE partial"
    );
    assert_eq!(text(&report, "stderr"), "CHANGE ignored\n");
    assert_eq!(number(&report, "exit_code"), 0);
    assert!(!tools.process_completion_waiting());
    process(&tools, "stop", &other, None);
    assert!(observer.notices_since(seen.cursor).updates.is_empty());
}

#[test]
fn watch_replaces_the_filter_for_future_lines_without_consuming_either_poll_cursor() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let command = format!(
        "{}; echo ERROR old; {}; echo ready; {}; echo job Failed >&2; \
         {}; echo ERROR obsolete; echo CHANGE wrong; echo CHANGE live >&2; \
         {}; echo CHANGE off >&2; exit 9",
        gate("past"),
        gate("ready"),
        gate("first"),
        gate("next"),
        gate("off")
    );
    let (id, _) = start(&tools, &command);
    release(&directory, "past");
    flush_line(&directory, &observer, &id, "ERROR old\n", "ready");
    let attached = tools.execute("process", &watch(&id, contains()));
    assert!(attached.get("error").is_none(), "{attached:?}");
    assert_alerts(&tools, &observer, Some(true));
    release(&directory, "first");
    wait_for_update(&observer, &id, "job Failed");

    let stderr = Value::object([
        ("prefix", Value::string("CHANGE")),
        ("stream", Value::string("stderr")),
    ]);
    let replaced = tools.execute("process", &watch(&id, stderr));
    assert!(replaced.get("error").is_none(), "{replaced:?}");
    release(&directory, "next");
    wait_for_update(&observer, &id, "live");
    let removed = process(&tools, "unwatch", &id, None);
    assert!(removed.get("error").is_none(), "{removed:?}");
    assert_alerts(&tools, &observer, None);
    release(&directory, "off");
    wait_for(|| tools.process_completion_waiting());
    assert!(observer.notices_since(0).updates.is_empty());
    let report = process(&tools, "poll", &id, None);
    assert_eq!(number(&report, "exit_code"), 9);
    assert_eq!(
        text(&report, "stdout"),
        "ERROR old\nready\nERROR obsolete\nCHANGE wrong\n"
    );
    assert_eq!(
        text(&report, "stderr"),
        "job Failed\nCHANGE live\nCHANGE off\n"
    );
}

#[test]
fn mute_discards_pending_updates_and_survives_reconfiguration_without_replay() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let command = format!(
        "{}; echo CHANGE queued; {}; echo ready; {}; echo ERROR muted; {}; echo done; \
         {}; echo CHANGE obsolete; echo ERROR visible",
        gate("go"),
        gate("ready"),
        gate("muted"),
        gate("done"),
        gate("resume")
    );
    let launched = bash(
        &tools,
        &command,
        &[("notify", prefix()), ("wait_ms", Value::number(0))],
    );
    let id = text(&launched, "process_id");
    assert_alerts(&tools, &observer, Some(true));
    release(&directory, "go");
    flush_line(&directory, &observer, &id, "CHANGE queued\n", "ready");
    assert!(!observer.toggle_alerts(&id).unwrap());
    assert_alerts(&tools, &observer, Some(false));
    let muted = observer.notices_since(0);
    assert!(muted.updates.is_empty() && muted.deadline.is_none());
    let replaced = tools.execute("process", &watch(&id, contains()));
    assert!(replaced.get("error").is_none(), "{replaced:?}");
    assert_alerts(&tools, &observer, Some(false));
    let removed = process(&tools, "unwatch", &id, None);
    assert!(removed.get("error").is_none(), "{removed:?}");
    assert_alerts(&tools, &observer, None);
    assert!(observer.toggle_alerts(&id).is_err());
    let reattached = tools.execute("process", &watch(&id, contains()));
    assert!(reattached.get("error").is_none(), "{reattached:?}");
    assert_alerts(&tools, &observer, Some(false));
    release(&directory, "muted");
    flush_line(&directory, &observer, &id, "ERROR muted\n", "done");
    assert!(observer.toggle_alerts(&id).unwrap());
    assert_alerts(&tools, &observer, Some(true));
    release(&directory, "resume");
    wait_for(|| tools.process_completion_waiting());
    wait_for_update(&observer, &id, "ERROR visible");
    assert!(text(&process(&tools, "poll", &id, None), "stdout").contains("ERROR muted\n"));
}

#[test]
fn changing_alerts_never_acknowledges_root_or_final_outcomes() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let (id, _) = start(
        &tools,
        &format!("{}; ({}; echo done) & exit 7", gate("go"), gate("end")),
    );
    release(&directory, "go");
    wait_for(|| tools.process_root_notice_waiting());
    let attached = tools.execute("process", &watch(&id, prefix()));
    assert!(attached.get("error").is_none(), "{attached:?}");
    assert!(tools.process_root_notice_waiting());
    let removed = process(&tools, "unwatch", &id, None);
    assert!(removed.get("error").is_none(), "{removed:?}");
    assert!(tools.process_root_notice_waiting());
    release(&directory, "end");
    wait_for(|| tools.process_completion_waiting());
    let late = tools.execute("process", &watch(&id, prefix()));
    assert!(late.get("error").is_some(), "{late:?}");
    assert!(tools.process_completion_waiting());
    let late = process(&tools, "unwatch", &id, None);
    assert!(late.get("error").is_some(), "{late:?}");
    assert!(tools.process_completion_waiting());
    let report = process(&tools, "poll", &id, None);
    assert_eq!(text(&report, "stdout"), "done\n");
    assert_eq!(number(&report, "exit_code"), 7);
    assert!(!tools.process_completion_waiting());
}

#[test]
fn cancelled_actions_leave_the_filter_intact_and_session_changes_drop_queued_alerts() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let old = observer(&tools);
    old.on_change(Arc::new(|| {}));
    let (id, _) = start(
        &tools,
        &format!(
            "{}; echo CHANGE live; {}; echo CHANGE queued; {}; echo ready; {}",
            gate("go"),
            gate("queue"),
            gate("ready"),
            gate("end")
        ),
    );
    let attached = tools.execute("process", &watch(&id, prefix()));
    assert!(attached.get("error").is_none(), "{attached:?}");
    let cancellation = Cancellation::default();
    cancellation.cancel();
    let replace = tools.execute_with_cancel("process", &watch(&id, contains()), &cancellation);
    assert_eq!(text(&replace, "error"), "Operation cancelled");
    let remove = process_with(&tools, "unwatch", &id, None, &cancellation);
    assert_eq!(text(&remove, "error"), "Operation cancelled");
    assert_alerts(&tools, &old, Some(true));
    release(&directory, "go");
    wait_for_update(&old, &id, "live");
    release(&directory, "queue");
    flush_line(&directory, &old, &id, "CHANGE queued\n", "ready");
    tools.stop_processes();
    let current = observer(&tools);
    current.on_change(Arc::new(|| {}));
    assert!(old.toggle_alerts(&id).is_err());
    assert!(old.notices_since(0).updates.is_empty());
    assert!(
        tools
            .execute("process", &watch(&id, prefix()))
            .get("error")
            .is_some()
    );
    let next = exec(&tools, "echo CHANGE fresh", &[("notify", prefix())]);
    assert_eq!(number(&next, "exit_code"), 0);
    wait_for_update(&current, &only(&current).id, "fresh");
}

#[test]
fn retiring_reported_processes_keeps_a_monitor_batch_until_the_interface_takes_it() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let monitor = bash(&tools, "echo 'CHANGE kept'", &[("notify", prefix())]);
    assert_eq!(number(&monitor, "exit_code"), 0, "{monitor:?}");
    // The model already has every result; later launches retire old entries.
    for _ in 0..40 {
        assert_eq!(number(&bash(&tools, "echo done", &[]), "exit_code"), 0);
    }
    let seen = observer.notices_since(0);
    assert_eq!(seen.updates.len(), 1);
    assert_eq!(text(&seen.updates[0], "stdout"), "kept");
    let id = text(&seen.updates[0], "process_id");
    bash(&tools, "echo done", &[]);
    assert!(
        !observer
            .processes()
            .unwrap()
            .iter()
            .any(|process| process.id == id)
    );
}
