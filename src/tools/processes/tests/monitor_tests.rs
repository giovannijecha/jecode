use super::wait_tests::observer;
use super::*;

#[test]
fn monitor_opt_in_is_validated_before_launch() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    for prefix in [
        Value::Bool(true),
        Value::string(""),
        Value::string("two words"),
        Value::string("a".repeat(65)),
        Value::string("VALID_BUT_NO_UI"),
    ] {
        let result = bash(&tools, "touch launched", &[("notify_prefix", prefix)]);
        assert!(text(&result, "error").contains("notify_prefix"));
    }
    assert!(observer.processes().unwrap().is_empty());
    assert!(!directory.path().join("launched").exists());
    assert!(!directory.path().join("logs").exists());
}

#[test]
fn monitor_batches_are_scoped_masked_and_independent_of_poll_and_exit() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::new("fixture-secret".into()));
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let (other, _) = start(&tools, &format!("echo CHANGE ordinary; {}", gate("stop")));
    let command = format!(
        "{}; printf 'CHANGE first\\nCHANGE fixture-'; {}; printf 'secret\\r\\nCHANGE partial'",
        gate("go"),
        gate("more")
    );
    let launched = bash(
        &tools,
        &command,
        &[
            ("notify_prefix", Value::string("CHANGE")),
            ("wait_ms", Value::number(0)),
        ],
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
        "CHANGE first\nCHANGE [redacted]\r\nCHANGE partial"
    );
    assert_eq!(number(&report, "exit_code"), 0);
    assert!(!tools.process_completion_waiting());
    process(&tools, "stop", &other, None);
    assert!(observer.notices_since(seen.cursor).updates.is_empty());
}

#[test]
fn retiring_reported_processes_keeps_a_monitor_batch_until_the_interface_takes_it() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    observer.on_change(Arc::new(|| {}));
    let monitor = bash(
        &tools,
        "echo 'CHANGE kept'",
        &[("notify_prefix", Value::string("CHANGE"))],
    );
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
