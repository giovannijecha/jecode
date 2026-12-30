use super::*;
use crate::{
    effort::Effort,
    json::Value,
    redact::Redactor,
    test_support::{Directory, stored_tool_call},
};
use std::{fs, io::Write};

mod attachment_tests;

fn message(role: &str, text: &str) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("content", Value::string(text)),
    ])
}

fn fixture() -> (Directory, Directory, Store, Document) {
    let directory = Directory::new();
    let home = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages = vec![
        message("system", "Fixture"),
        message("user", "Original request"),
    ];
    (directory, home, store, doc)
}

#[test]
fn current_session_versions_round_trip() {
    let (_directory, _home, store, doc) = fixture();
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let bytes = fs::read_to_string(store.journal_path(&doc.id)).unwrap();
    let checkpoint = crate::json::parse(bytes.trim_end()).unwrap();
    assert_eq!(checkpoint.get("format_version"), Some(&Value::number(4)));
    assert_eq!(
        checkpoint
            .get("state")
            .and_then(|state| state.get("format_version")),
        Some(&Value::number(2))
    );
    assert_eq!(store.load(&doc.id).unwrap().0.messages, doc.messages);
}

#[test]
fn replay_never_discards_an_unfinished_question_draft() {
    let (_directory, _home, store, doc) = fixture();
    store.create(&doc.id).unwrap().save(&doc).unwrap();
    let path = store.journal_path(&doc.id);
    let saved = fs::read_to_string(&path).unwrap();
    let with_question = |draft: &str| {
        saved.replacen(
            r#""input":{"#,
            &format!(r#""input":{{"question":{draft},"#),
            1,
        )
    };
    fs::write(&path, with_question("null")).unwrap();
    assert!(store.load(&doc.id).is_ok());
    let pending = with_question(
        r#"{"id":"q","step":0,"answers":[{"text":"draft","caret":5,"choices":[],"other":true,"row":0}]}"#,
    );
    fs::write(&path, &pending).unwrap();
    assert!(matches!(store.load(&doc.id), Err(error) if error.contains(UNSUPPORTED)));
    assert_eq!(fs::read_to_string(path).unwrap(), pending);
}

#[test]
fn a_current_journal_with_a_missing_collaborator_log_is_rejected_unchanged() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.messages[1] = message("user", "fixture-secret");
    doc.events.push(Value::object([
        ("type", Value::string("collaboration")),
        ("kind", Value::string("created")),
        ("sequence", Value::number(1)),
        ("after_message", Value::number(doc.messages.len())),
        (
            "records",
            Value::Array(vec![Value::object([
                ("id", Value::string("a1")),
                ("number", Value::number(1)),
                ("state", Value::string("returned")),
                ("log", Value::Array(vec![])),
            ])]),
        ),
    ]));
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let path = store.journal_path(&doc.id);
    let saved = fs::read_to_string(&path).unwrap();
    let mut checkpoint = crate::json::parse(saved.trim_end()).unwrap();
    let Value::Object(fields) = &mut checkpoint else {
        unreachable!()
    };
    let Value::Array(events) = fields.get_mut("events").unwrap() else {
        unreachable!()
    };
    let Value::Object(event) = &mut events[0] else {
        unreachable!()
    };
    let Value::Array(records) = event.get_mut("records").unwrap() else {
        unreachable!()
    };
    let Value::Object(record) = &mut records[0] else {
        unreachable!()
    };
    record.remove("log");
    let bytes = format!("{}\n", checkpoint.encode()).into_bytes();
    fs::write(&path, &bytes).unwrap();
    let error = match Handle::open(store, &doc.id, Redactor::new("fixture-secret".into())) {
        Err(error) => error,
        Ok(_) => panic!("collaborator without a log was accepted"),
    };
    assert!(
        error.contains("Unsupported collaborator log format"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn reused_tool_ids_keep_each_change_separate_from_the_result_after_reload() {
    let (_directory, _home, store, mut doc) = fixture();
    let changes = [("one\n", "two\n"), ("two\n", "end\n")]
        .map(|(old, new)| crate::file_change::Change::between(Some(old), new).unwrap());
    for change in &changes {
        let call = stored_tool_call("reused", "edit", Value::object([]));
        doc.messages.push(Value::object([
            ("role", Value::string("assistant")),
            ("tool_calls", Value::Array(vec![call])),
        ]));
        doc.messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string("reused")),
            ("content", Value::string("{\"bytes_written\":4}")),
        ]));
        doc.events.push(Value::object([
            ("type", Value::string("tool_change")),
            ("after_message", Value::number(doc.messages.len())),
            ("tool_call_id", Value::string("reused")),
            ("change", change.value()),
        ]));
    }
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    let restored = handle.snapshot();
    assert_eq!(restored.messages, doc.messages);
    assert_eq!(restored.events, doc.events);
    for (event, after) in restored.events.iter().zip([4, 6]) {
        assert_eq!(
            event.get("after_message").and_then(Value::as_usize),
            Some(after)
        );
        assert_eq!(
            event.get("tool_call_id"),
            restored.messages[after - 1].get("tool_call_id")
        );
    }
}

#[test]
fn operational_arguments_survive_journal_resume_and_record_projection() {
    let (_directory, _home, store, mut doc) = fixture();
    let read = Value::object([
        ("path", Value::string("src/lib.rs")),
        ("offset", Value::number(23)),
        ("limit", Value::number(50)),
    ]);
    let bash = Value::object([
        ("command", Value::string("cargo test --locked --offline")),
        ("timeout_seconds", Value::number(30)),
    ]);
    let calls = vec![
        stored_tool_call("read-range", "read", read.clone()),
        stored_tool_call("bash-check", "bash", bash.clone()),
        stored_tool_call(
            "read-defaults",
            "read",
            Value::object([("path", Value::string("README.md"))]),
        ),
    ];
    doc.messages.push(Value::object([
        ("role", Value::string("assistant")),
        ("tool_calls", Value::Array(calls)),
    ]));
    for id in ["read-range", "bash-check", "read-defaults"] {
        doc.messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(id)),
            ("content", Value::string("{}")),
        ]));
    }

    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    let restored = handle.snapshot();
    assert_eq!(restored.messages, doc.messages);
    let tools: Vec<_> = restored
        .records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Tool {
                id,
                name,
                arguments,
                ..
            } => Some((id, name, arguments)),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0].0, "read-range");
    assert_eq!(tools[0].1, "read");
    assert_eq!(tools[0].2, read);
    assert_eq!(tools[1].0, "bash-check");
    assert_eq!(tools[1].1, "bash");
    assert_eq!(tools[1].2, bash);
    assert_eq!(tools[2].0, "read-defaults");
    assert_eq!(tools[2].1, "read");
    assert_eq!(
        tools[2].2,
        Value::object([("path", Value::string("README.md"))])
    );
    assert!(tools[2].2.get("work").is_none());
    assert!(tools[2].2.get("description").is_none());
}

#[test]
fn long_history_passes_the_previous_save_limit_and_each_checkpoint_appends_only_new_data() {
    let (_directory, _home, store, mut doc) = fixture();
    let lease = store.create(&doc.id).unwrap();
    let text = "x".repeat(1024 * 1024);
    let path = store.journal_path(&doc.id);
    for _ in 0..65 {
        let previous = fs::metadata(&path).map_or(0, |metadata| metadata.len());
        doc.messages.push(message("assistant", &text));
        lease.save(&doc).unwrap();
        let added = fs::metadata(&path).unwrap().len() - previous;
        assert!(added < text.len() as u64 + 4096);
    }
    assert!(fs::metadata(&path).unwrap().len() > 64 * 1024 * 1024);
    drop(lease);
    let loaded = store.fixture_load(&doc.id).unwrap();
    assert_eq!(loaded.messages.len(), 67);
    assert_eq!(loaded.messages.last(), doc.messages.last());
}

#[test]
fn a_failed_repair_keeps_the_torn_tail_until_inspect_is_durable() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.mode = Some(crate::mode::Mode::Full);
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let path = store.journal_path(&doc.id);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{unfinished")
        .unwrap();
    let damaged = fs::read(&path).unwrap();
    let lease = store.acquire(&doc.id).unwrap();
    let mut incomplete = doc.clone();
    incomplete.messages.clear();
    assert!(lease.save(&incomplete).is_err());
    drop(lease);
    assert_eq!(fs::read(path).unwrap(), damaged);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    assert_eq!(handle.snapshot().current_mode(), crate::mode::Mode::Inspect);
}

#[test]
fn a_prepared_resume_refuses_to_overwrite_a_changed_journal() {
    for torn in [false, true] {
        let (_directory, _home, store, doc) = fixture();
        let lease = store.create(&doc.id).unwrap();
        lease.save(&doc).unwrap();
        drop(lease);
        let path = store.journal_path(&doc.id);
        let mut bytes = fs::read(&path).unwrap();
        if torn {
            bytes.extend_from_slice(b"{unfinished");
            fs::write(&path, &bytes).unwrap();
        }
        let (handle, _) = Handle::prepare_resume(store, &doc.id, Redactor::empty()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        bytes.extend_from_slice(b" changed outside the session lease");
        fs::write(&path, &bytes).unwrap();
        assert!(
            handle
                .flush()
                .unwrap_err()
                .contains("changed outside this session")
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn a_prepared_resume_refuses_a_same_size_replacement() {
    let (_directory, _home, store, doc) = fixture();
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let path = store.journal_path(&doc.id);
    let original = fs::read_to_string(&path).unwrap();
    let (handle, _) = Handle::prepare_resume(store, &doc.id, Redactor::empty()).unwrap();

    let replacement = original.replacen("\"format_version\":4", "\"format_version\":5", 1);
    assert_ne!(replacement, original);
    assert_eq!(replacement.len(), original.len());
    crate::disk::atomic_write_with(&path, |file| {
        file.write_all(replacement.as_bytes())?;
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(60))
    })
    .unwrap();
    assert!(
        handle
            .flush()
            .unwrap_err()
            .contains("changed outside this session")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), replacement);
}

#[test]
fn a_torn_final_transaction_recovers_prior_work_and_preserves_the_uncommitted_bytes() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.mode = Some(crate::mode::Mode::Full);
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    doc.messages.push(message("assistant", "Already finished"));
    lease.save(&doc).unwrap();
    drop(lease);
    let path = store.journal_path(&doc.id);
    let torn = b"{\"sequence\":2,\"messages\":[unfinished";
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(torn)
        .unwrap();
    let (handle, status) =
        Handle::open(store.clone(), &doc.id, Redactor::new("fixture-key".into())).unwrap();
    assert!(status.contains("last valid checkpoint"));
    assert_eq!(handle.snapshot().current_mode(), crate::mode::Mode::Inspect);
    assert_eq!(
        store.fixture_load(&doc.id).unwrap().current_mode(),
        crate::mode::Mode::Inspect
    );
    assert_eq!(handle.snapshot().messages, doc.messages);
    assert_eq!(store.fixture_load(&doc.id).unwrap().messages, doc.messages);
    let damaged = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().contains("damaged"))
        .unwrap();
    assert_eq!(fs::read(damaged.path()).unwrap(), torn);
    // The set-aside tail stays beside the journal it came from.
    assert_eq!(
        path.parent(),
        Some(store.session_directory(&doc.id).as_path())
    );
    assert!(
        damaged
            .file_name()
            .to_string_lossy()
            .starts_with("session.jsonl.damaged-")
    );
}

#[test]
fn incomplete_invalid_or_unsupported_first_record_is_rejected_unchanged() {
    for variant in 0..5 {
        let (_directory, _home, store, doc) = fixture();
        let record = match variant {
            0 => Vec::new(),
            1 => b"{\"sequence\":0,unfinished".to_vec(),
            2 => b"not json\n".to_vec(),
            3 => b"{\"format\":\"jecode.session.journal\",\"format_version\":5}\n".to_vec(),
            _ => {
                let mut state = doc.state_value();
                let Value::Object(fields) = &mut state else {
                    unreachable!()
                };
                fields.insert("id".into(), Value::string("123-456-789"));
                format!(
                    "{}\n",
                    Value::object([
                        ("format", Value::string("jecode.session.journal")),
                        ("format_version", Value::number(2)),
                        ("sequence", Value::number(0)),
                        ("messages_from", Value::number(0)),
                        ("events_from", Value::number(0)),
                        ("messages", Value::Array(doc.messages.clone())),
                        ("events", Value::Array(vec![])),
                        ("state", state),
                    ])
                    .encode()
                )
                .into_bytes()
            }
        };
        let journal = store.journal_path(&doc.id);
        fs::create_dir_all(journal.parent().unwrap()).unwrap();
        fs::write(&journal, &record).unwrap();
        let listing = store.list().unwrap();
        assert!(listing.sessions.is_empty());
        assert_eq!(listing.warnings.len(), 1);
        assert!(Handle::open(store, &doc.id, Redactor::empty()).is_err());
        assert_eq!(fs::read(&journal).unwrap(), record);
    }
}

#[test]
fn streaming_checkpoints_grow_linearly_and_recover_the_last_complete_utf8_prefix() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.pending.active = true;
    doc.context.summary = "An unchanged continuity summary".repeat(1024);
    doc.input.history = vec!["An unchanged prompt".repeat(1024).into()];
    let id = doc.id.clone();
    let handle = Handle::new(store.clone(), doc, Redactor::empty());
    handle.flush().unwrap();
    let text = "🦀".repeat(64 * 1024);
    for end in (4096..=text.len()).step_by(4096) {
        handle.partial(&text[..end]).unwrap();
        handle.flush().unwrap();
    }
    let path = store.journal_path(&id);
    assert!(fs::metadata(&path).unwrap().len() < text.len() as u64 * 2);
    assert_eq!(store.fixture_load(&id).unwrap().pending.partial, text);
    drop(handle);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"format_version\":3,\"partial\":unfinished")
        .unwrap();
    let (recovered, status) = Handle::open(store, &id, Redactor::empty()).unwrap();
    assert!(status.contains("last valid checkpoint"));
    let doc = recovered.snapshot();
    assert!(!doc.pending.active);
    assert!(
        doc.events
            .iter()
            .any(|event| event.get("partial_text").and_then(Value::as_str) == Some(text.as_str()))
    );
}

#[test]
fn streaming_resets_and_replacements_do_not_mix_attempts_or_redacted_prefixes() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.pending.active = true;
    let id = doc.id.clone();
    let handle = Handle::new(store.clone(), doc, Redactor::new("fixture-secret".into()));
    for text in [
        "First 🦀 attempt",
        "",
        "Second 🦀 fixture-",
        "Second 🦀 fixture-secret",
        "Final 🦀",
    ] {
        handle.partial(text).unwrap();
        handle.flush().unwrap();
        assert_eq!(
            store.fixture_load(&id).unwrap().pending.partial,
            Redactor::new("fixture-secret".into()).text(text)
        );
    }
    assert!(
        !fs::read_to_string(store.journal_path(&id))
            .unwrap()
            .contains("fixture-secret")
    );
}

#[test]
fn a_completed_stream_keeps_the_final_message_and_has_bounded_journal_growth() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.pending.active = true;
    let lease = store.create(&doc.id).unwrap();
    let text = "x".repeat(256 * 1024);
    for end in (4096..=text.len()).step_by(4096) {
        doc.pending.partial = text[..end].into();
        lease.save(&doc).unwrap();
    }
    doc.messages.push(message("assistant", &text));
    doc.pending = Pending::default();
    lease.save(&doc).unwrap();
    let saved = store.fixture_load(&doc.id).unwrap();
    assert_eq!(
        saved
            .messages
            .last()
            .unwrap()
            .get("content")
            .and_then(Value::as_str),
        Some(text.as_str())
    );
    assert!(saved.pending.partial.is_empty());
    assert!(!saved.pending.active);
    let bytes = fs::metadata(store.journal_path(&doc.id)).unwrap().len();
    assert!(
        bytes < text.len() as u64 * 3,
        "Completed journal contains {bytes} bytes"
    );
}

#[test]
fn invalid_delta_boundaries_and_future_journals_are_left_unchanged() {
    let (_directory, _home, store, mut doc) = fixture();
    doc.pending.active = true;
    doc.pending.partial = "🦀".into();
    let lease = store.acquire(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let path = store.journal_path(&doc.id);
    let original = fs::read_to_string(&path).unwrap();
    for (version, keep) in [(4, 1), (4, 99), (5, 0), (3, 0)] {
        let record = Value::object([
            ("format", Value::string("jecode.session.journal")),
            ("format_version", Value::number(version)),
            ("sequence", Value::number(1)),
            ("messages_from", Value::number(doc.messages.len())),
            ("events_from", Value::number(doc.events.len())),
            ("messages", Value::Array(vec![])),
            ("events", Value::Array(vec![])),
            ("state", Value::object([])),
            (
                "partial",
                Value::object([
                    ("keep_bytes", Value::number(keep)),
                    ("text", Value::string("bad")),
                ]),
            ),
        ]);
        let damaged = format!("{original}{}\n", record.encode());
        fs::write(&path, &damaged).unwrap();
        assert!(Handle::open(store.clone(), &doc.id, Redactor::empty()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
    }
}

#[test]
fn a_saved_tail_appends_like_the_whole_history_and_a_gap_is_refused() {
    let (_directory, _home, store, mut doc) = fixture();
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    doc.messages.push(message("assistant", "First answer"));
    doc.events.push(Value::object([
        ("type", Value::string("note")),
        ("after_message", Value::number(3)),
    ]));
    let (messages, events) = lease.history().unwrap();
    assert_eq!((messages, events), (2, 0));
    let path = store.journal_path(&doc.id);
    let before = fs::read(&path).unwrap();
    let state = doc.without_history();
    let gap = journal::Tail {
        document: &state,
        messages_from: 3,
        messages: &[],
        events_from: 1,
        events: &[],
    };
    assert!(
        lease
            .save_tail(
                &gap,
                &doc.preview(),
                crate::sessions::Summary::from_document(&doc).prompts
            )
            .is_err()
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "a refused tail writes nothing"
    );
    let tail = journal::Tail {
        document: &state,
        messages_from: messages,
        messages: &doc.messages[messages..],
        events_from: events,
        events: &doc.events[events..],
    };
    lease
        .save_tail(
            &tail,
            &doc.preview(),
            crate::sessions::Summary::from_document(&doc).prompts,
        )
        .unwrap();
    assert_eq!(lease.history(), Some((3, 1)));
    drop(lease);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    let restored = handle.snapshot();
    assert_eq!(restored.messages, doc.messages);
    assert_eq!(restored.events, doc.events);
}

#[test]
fn journal_delta_clears_provider_usage_account_after_switching_to_api_key() {
    let (_directory, _home, store, doc) = fixture();
    let account =
        crate::conversation::Origin::with_account("openai", "gpt-5", Some("acct-1".into()));
    let api_key = crate::conversation::Origin::new("openrouter", "fixture/model");
    let usage = |tokens| crate::backend::Usage {
        total_tokens: Some(tokens),
        ..crate::backend::Usage::default()
    };
    doc.context.reported.observe(account, &usage(1200));
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    doc.context.reported.observe(api_key.clone(), &usage(4200));
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    assert_eq!(
        handle.snapshot().context.reported.tokens_for(&api_key),
        Some(4200)
    );
}

#[test]
fn preview_falls_back_from_blank_request_to_draft_and_empty() {
    let (_directory, _home, _store, mut doc) = fixture();
    doc.messages.truncate(1);
    assert_eq!(doc.preview(), "");
    doc.messages.push(message("user", "  \n\t "));
    doc.input.draft = crate::sessions::Draft {
        text: "Draft request".into(),
        cursor: 13,
        attachments: Vec::new(),
    };
    assert_eq!(doc.preview(), "Draft request");
    doc.input.draft = crate::sessions::Draft::default();
    assert_eq!(doc.preview(), "");
}
