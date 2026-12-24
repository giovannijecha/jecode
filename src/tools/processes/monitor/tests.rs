use super::Source::{Stderr, Stdout};
use super::*;
use crate::json::parse;
use crate::output::Store;
use crate::test_support::Directory;
use std::sync::atomic::{AtomicUsize, Ordering};

fn prefix() -> Value {
    Value::object([("prefix", Value::string("MSG"))])
}

fn configured(notify: &Value) -> Updates {
    let registry = Registry::default();
    registry.scope().set_listener(Arc::new(|| {}));
    registry
        .monitor_updates(&Value::object([("notify", notify.clone())]))
        .unwrap()
        .unwrap()
}

#[test]
fn notify_is_strict_and_limits_literals_by_byte_length() {
    for input in [
        "null",
        "false",
        "[]",
        "{}",
        r#"{"prefix":"MSG","contains":["text"]}"#,
        r#"{"prefix":"MSG","extra":false}"#,
        r#"{"prefix":"MSG","stream":null}"#,
        r#"{"prefix":"MSG","stream":"out"}"#,
        r#"{"prefix":""}"#,
        r#"{"prefix":"A.B"}"#,
        r#"{"prefix":"é"}"#,
        r#"{"contains":"text"}"#,
        r#"{"contains":[]}"#,
        r#"{"contains":["ok",false]}"#,
        r#"{"contains":[""]}"#,
        r#"{"contains":["  "]}"#,
        r#"{"contains":["a\tb"]}"#,
        r#"{"contains":["x\u0085"]}"#,
    ] {
        assert!(Filter::parse(&parse(input).unwrap()).is_err(), "{input}");
    }
    let contains =
        |term: String, n| Value::object([("contains", Value::Array(vec![Value::string(term); n]))]);
    assert!(Filter::parse(&contains("é".repeat(64), 8)).is_ok());
    assert!(Filter::parse(&contains("é".repeat(65), 1)).is_err());
    assert!(Filter::parse(&contains("x".into(), 9)).is_err());
    let token = |n| Value::object([("prefix", Value::string("A0_-".repeat(n)))]);
    assert!(Filter::parse(&token(16)).is_ok());
    assert!(Filter::parse(&token(17)).is_err());
}

#[test]
fn contains_is_literal_ascii_insensitive_or_and_prefix_is_exact() {
    let filter = Filter::parse(&parse(r#"{"contains":["a.*B","Écho"]}"#).unwrap()).unwrap();
    assert!(filter.watches(Stdout) && filter.watches(Stderr));
    assert_eq!(
        filter.message(b"left A.*b right\n").unwrap(),
        "left A.*b right"
    );
    assert!(filter.message("ÉCHO\n".as_bytes()).is_some());
    assert!(filter.message("axxb écho\n".as_bytes()).is_none());
    let filter = Filter::parse(&prefix()).unwrap();
    assert!(filter.watches(Stdout) && !filter.watches(Stderr));
    for text in ["msg no", " MSG no", "MSG\tno", "MSG  \r\n", "MSGextra"] {
        assert!(filter.message(text.as_bytes()).is_none());
    }
    assert_eq!(
        filter.message(b"MSG yes\tindeed\x1b\r\n").unwrap(),
        "yes indeed"
    );
    for (stream, out, err) in [
        ("stdout", true, false),
        ("stderr", false, true),
        ("both", true, true),
    ] {
        let filter = Filter::parse(&Value::object([
            ("prefix", Value::string("MSG")),
            ("stream", Value::string(stream)),
        ]))
        .unwrap();
        assert_eq!((filter.watches(Stdout), filter.watches(Stderr)), (out, err));
    }
}

#[test]
fn late_watch_observes_only_masked_new_lines_on_independent_spools() {
    let registry = Registry::default();
    let args = Value::object([]);
    assert!(registry.monitor_updates(&args).unwrap().is_none());
    assert!(
        registry
            .monitor_updates(&Value::object([("notify", prefix())]))
            .is_err()
    );
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    registry.scope().set_listener(Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    }));
    let updates = registry.monitor_updates(&args).unwrap().unwrap();
    assert_eq!(updates.enabled(), None);
    assert!(updates.toggle().is_err());
    let directory = Directory::new();
    let store = Store::new(
        directory.path().join("logs"),
        Redactor::new("fixture-secret".into()),
    );
    let mut logs = store.create().unwrap();
    updates.attach(&mut logs.stdout, &mut logs.stderr);
    logs.stdout.write(b"old").unwrap();
    logs.stderr.write(b"old").unwrap();
    updates
        .watch(&parse(r#"{"contains":["secret","done"]}"#).unwrap())
        .unwrap();
    logs.stdout.write(b" DONE\nfixture-").unwrap();
    logs.stderr.write(b" DONE\nDO").unwrap();
    logs.stdout.write(b"secret\nDone fixture-").unwrap();
    assert_eq!(wakes.load(Ordering::Relaxed), 0);
    logs.stderr.write(b"NE error\r\n").unwrap();
    logs.stdout.write(b"secret\nDONE partial").unwrap();
    logs.stdout.finish().unwrap();
    logs.stderr.finish().unwrap();
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    let batch = updates.monitor.lock().unwrap().pending.take().unwrap();
    assert!(batch.stderr);
    assert_eq!(batch.count, 2);
    assert_eq!(batch.messages, ["DONE error", "Done [redacted]"]);
}

#[test]
fn a_filter_change_during_publication_skips_the_old_write_and_its_partial_line() {
    let updates = configured(&prefix());
    let before = updates
        .monitor
        .lock()
        .unwrap()
        .generation
        .load(Ordering::Acquire);
    updates.watch(&prefix()).unwrap();
    let mut monitor = updates.monitor.lock().unwrap();
    let after = monitor.generation.load(Ordering::Acquire);
    assert!(!monitor.published(Stdout, b"MSG stale\nold", false, before));
    assert!(monitor.published(Stdout, b"MSG suffix\nMSG new\n", false, after));
    assert_eq!(monitor.pending.take().unwrap().messages, ["new"]);
    // The old write ended in a fragment held back by credential masking.
    assert!(!monitor.published(Stdout, b"MSG stale\n", true, before));
    assert!(!monitor.published(Stdout, b"MSG withheld\n", false, after));
}

#[test]
fn mute_survives_reconfiguration_and_unwatch_without_replaying_old_lines() {
    let updates = configured(&prefix());
    let send = |source, bytes: &[u8]| updates.monitor.lock().unwrap().observe(source, bytes);
    assert_eq!(updates.enabled(), Some(true));
    assert!(send(Stdout, b"MSG old\npartial"));
    assert!(updates.watch(&Value::Null).is_err());
    assert!(updates.monitor.lock().unwrap().pending.is_some());
    assert!(!updates.toggle().unwrap());
    assert!(updates.monitor.lock().unwrap().pending.is_none());
    updates.watch(&prefix()).unwrap();
    assert_eq!(updates.enabled(), Some(false));
    updates.unwatch();
    assert_eq!(updates.enabled(), None);
    updates
        .watch(&parse(r#"{"prefix":"NEW","stream":"both"}"#).unwrap())
        .unwrap();
    assert_eq!(updates.enabled(), Some(false));
    assert!(!send(Stderr, b"NEW muted\npartial"));
    assert!(updates.toggle().unwrap());
    assert!(!send(Stdout, b"NEW suffix\n"));
    assert!(!send(Stderr, b"NEW suffix\n"));
    assert!(send(Stderr, b"NEW live\npartial"));
    updates.watch(&prefix()).unwrap();
    assert!(updates.monitor.lock().unwrap().pending.is_none());
    assert!(!send(Stderr, b"ignored"));
    updates
        .watch(&parse(r#"{"prefix":"MSG","stream":"stderr"}"#).unwrap())
        .unwrap();
    assert!(!send(Stderr, b"MSG suffix\n"));
    assert!(send(Stderr, b"MSG pending\n"));
    updates.unwatch();
    assert!(updates.monitor.lock().unwrap().pending.is_none());
}

#[test]
fn oversized_and_invalid_lines_do_not_restart_at_chunk_boundaries() {
    let updates = configured(&prefix());
    let mut monitor = updates.monitor.lock().unwrap();
    assert!(!monitor.observe(Stdout, &vec![b'x'; MAX_LINE * 10]));
    assert!(!monitor.observe(Stdout, b"MSG suffix\nMSG \xff\nMSG \xc3"));
    assert!(monitor.observe(Stdout, b"\xa9\n"));
    let batch = monitor.pending.take().unwrap();
    assert!(!batch.stderr);
    assert_eq!(batch.messages, ["é"]);
}

#[test]
fn first_match_sets_a_fixed_deadline_and_duplicates_only_increase_the_count() {
    let updates = configured(&prefix());
    let mut monitor = updates.monitor.lock().unwrap();
    let before = Instant::now();
    assert!(monitor.observe(Stdout, b"MSG 1\n"));
    let due = monitor.pending.as_ref().unwrap().due;
    assert!(due >= before + Duration::from_millis(500));
    assert!(due <= Instant::now() + Duration::from_millis(500));
    assert!(!monitor.observe(
        Stdout,
        b"MSG 1\nMSG 2\nMSG 3\nMSG 3\nMSG 4\nMSG 5\nMSG 4\nMSG 4\n"
    ));
    let batch = monitor.pending.take().unwrap();
    assert_eq!(batch.due, due);
    assert_eq!(batch.count, 9);
    assert_eq!(batch.messages, ["2", "3", "4", "5", "4"]);
    assert!(monitor.observe(Stdout, b"MSG 4\n"));
}

#[test]
fn a_withheld_secret_prefix_is_already_part_of_a_line_at_watch_and_unmute() {
    let home = Directory::new();
    let store = Store::new(
        home.path().join("logs"),
        Redactor::new("fixture-secret".into()),
    );
    let mut logs = store.create().unwrap();
    let updates = configured(&prefix());
    updates.attach(&mut logs.stdout, &mut logs.stderr);
    updates.unwatch();
    logs.stdout.write(b"fixture-").unwrap();
    updates
        .watch(&parse(r#"{"contains":["error"]}"#).unwrap())
        .unwrap();
    logs.stdout.write(b"error\n").unwrap();
    assert!(updates.monitor.lock().unwrap().pending.is_none());
    assert!(!updates.toggle().unwrap());
    logs.stderr.write(b"old\nfixture-").unwrap();
    assert!(updates.toggle().unwrap());
    logs.stderr.write(b"error\nnew error\n").unwrap();
    let batch = updates.monitor.lock().unwrap().pending.take().unwrap();
    assert_eq!(batch.messages, ["new error"]);
}

#[test]
fn registering_a_credential_mid_line_masks_its_remaining_bytes_before_matching() {
    let home = Directory::new();
    let mut store = Store::new(home.path().join("logs"), Redactor::empty());
    let mut logs = store.create().unwrap();
    let updates = configured(&parse(r#"{"contains":["error"]}"#).unwrap());
    updates.attach(&mut logs.stdout, &mut logs.stderr);
    logs.stdout.write(b"old\nfixture-").unwrap();
    store.include(Redactor::new("fixture-error-token".into()));
    logs.stdout.write(b"error-").unwrap();
    logs.stdout.write(b"token\nreal error\n").unwrap();
    logs.stdout.finish().unwrap();
    let saved = std::fs::read_to_string(store.resolve(&logs.stdout_ref).unwrap()).unwrap();
    assert_eq!(saved, "old\nfixture-[redacted]\nreal error\n");
    let batch = updates.monitor.lock().unwrap().pending.take().unwrap();
    assert_eq!(batch.messages, ["real error"]);
}

#[test]
fn late_credentials_are_masked_before_matching_on_an_open_spool() {
    let home = Directory::new();
    let mut store = Store::new(home.path().join("logs"), Redactor::empty());
    let mut logs = store.create().unwrap();
    let updates = configured(&prefix());
    updates.attach(&mut logs.stdout, &mut logs.stderr);
    store.include(Redactor::new("fixture-error-token".into()));
    updates
        .watch(&parse(r#"{"contains":["error"]}"#).unwrap())
        .unwrap();
    logs.stdout.write(b"fixture-error-").unwrap();
    logs.stdout.write(b"token\n").unwrap();
    assert!(updates.monitor.lock().unwrap().pending.is_none());
    assert_eq!(
        std::fs::read_to_string(store.resolve(&logs.stdout_ref).unwrap()).unwrap(),
        "[redacted]\n"
    );
}
