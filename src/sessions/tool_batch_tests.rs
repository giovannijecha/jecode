use super::*;
use crate::{
    effort::Effort,
    json::{self, Value},
    redact::Redactor,
    test_support::{Directory, stored_tool_call},
};
use std::sync::{Arc, Mutex};

fn document(directory: &Directory) -> Document {
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages = vec![
        Value::object([
            ("role", Value::string("system")),
            ("content", Value::string("Fixture")),
        ]),
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Run independent calls")),
        ]),
        Value::object([
            ("role", Value::string("assistant")),
            ("content", Value::Null),
            (
                "tool_calls",
                Value::Array(vec![
                    stored_tool_call("slow", "bash", Value::object([])),
                    stored_tool_call("fast", "write", Value::object([])),
                    stored_tool_call("later", "read", Value::object([])),
                ]),
            ),
        ]),
    ];
    doc.pending.active = true;
    doc
}

fn receipt(id: &str, result: Value, change: Value) -> Value {
    Value::object([
        ("id", Value::string(id)),
        ("result", result),
        (
            "timing",
            Value::object([
                ("type", Value::string("tool_timing")),
                ("total_ms", Value::number(12)),
            ]),
        ),
        ("change", change),
    ])
}

fn archive(doc: &Document, redactor: Redactor) -> crate::export::Archive {
    crate::export::Archive {
        backend: doc.backend.clone(),
        model: doc.model.clone().unwrap(),
        directory: doc.directory.clone(),
        messages: Arc::new(Mutex::new(doc.messages.clone())),
        redactor,
        effort: doc.effort,
        events: Arc::new(Mutex::new(doc.events.clone())),
    }
}

#[test]
fn mirrored_batch_recovers_in_source_order_with_timing_and_change() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut doc = document(&directory);
    let change = crate::file_change::Change::between(Some("old\n"), "new\n").unwrap();
    doc.pending.batch = vec!["slow".into(), "fast".into()];
    doc.pending.reads = doc.pending.batch.clone();
    doc.pending.completed = vec![receipt(
        "fast",
        Value::object([("bytes_written", Value::number(4))]),
        change.value(),
    )];
    let lease = store.create(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::empty()).unwrap();
    let recovered = handle.snapshot();
    let ids: Vec<_> = recovered.messages[3..]
        .iter()
        .map(|message| message.get("tool_call_id").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(ids, ["slow", "fast", "later"]);
    assert_eq!(
        recovered.messages[3].get("is_error"),
        Some(&Value::Bool(true))
    );
    assert_eq!(recovered.messages[4].get("is_error"), None);
    assert_eq!(
        recovered.messages[5].get("is_error"),
        Some(&Value::Bool(true))
    );
    let results: Vec<_> = recovered.messages[3..]
        .iter()
        .map(|message| {
            json::parse(message.get("content").and_then(Value::as_str).unwrap()).unwrap()
        })
        .collect();
    assert_eq!(
        results[0].get("outcome").and_then(Value::as_str),
        Some("unknown")
    );
    assert_eq!(results[1].get("bytes_written"), Some(&Value::number(4)));
    assert_eq!(
        results[2].get("outcome").and_then(Value::as_str),
        Some("not_executed")
    );
    let saved_change = recovered
        .events
        .iter()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("tool_change"))
        .unwrap();
    assert_eq!(
        saved_change.get("tool_call_id").and_then(Value::as_str),
        Some("fast")
    );
    assert_eq!(saved_change.get("after_message"), Some(&Value::number(5)));
    assert_eq!(saved_change.get("change"), Some(&change.value()));
    let timing = recovered
        .events
        .iter()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("tool_timing"))
        .unwrap();
    assert_eq!(
        timing.get("tool_call_id").and_then(Value::as_str),
        Some("fast")
    );
    assert_eq!(timing.get("name").and_then(Value::as_str), Some("write"));
    assert_eq!(timing.get("after_message"), Some(&Value::number(5)));
    assert!(recovered.pending.batch.is_empty());
    assert!(recovered.pending.completed.is_empty());
}

#[test]
fn recovery_validates_generated_events_before_saving_any_changes() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut doc = document(&directory);
    doc.pending.batch = vec!["slow".into()];
    // The timing object only becomes an event when recovery appends the receipt.
    doc.pending.completed = vec![Value::object([
        ("id", Value::string("slow")),
        ("result", Value::object([])),
        (
            "timing",
            Value::object([("kind", Value::string("invalid"))]),
        ),
        ("change", Value::Null),
    ])];
    store.create(&doc.id).unwrap().save(&doc).unwrap();
    let journal = store.fixture_journal(&doc.id);
    let before = std::fs::read(&journal).unwrap();
    let error = Handle::open(store, &doc.id, Redactor::empty())
        .err()
        .expect("invalid timing event");
    assert!(error.contains("Invalid saved event kind"), "{error}");
    assert_eq!(std::fs::read(journal).unwrap(), before);
}

#[test]
fn reverse_completion_order_recovers_both_known_results_without_reexecution() {
    let directory = Directory::new();
    let mut doc = document(&directory);
    doc.pending.batch = vec!["slow".into(), "fast".into()];
    doc.pending.completed = vec![
        receipt(
            "fast",
            Value::object([("value", Value::string("second"))]),
            Value::Null,
        ),
        receipt(
            "slow",
            Value::object([("value", Value::string("first"))]),
            Value::Null,
        ),
    ];
    let mut recovered = Document::parse(&doc.value()).unwrap();
    assert!(recovered.recover());
    let values: Vec<_> = recovered.messages[3..5]
        .iter()
        .map(|message| {
            json::parse(message.get("content").and_then(Value::as_str).unwrap())
                .unwrap()
                .get("value")
                .and_then(Value::as_str)
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(values, ["first", "second"]);
}

#[test]
fn recovery_classifies_a_completed_command_without_rewriting_existing_messages() {
    let directory = Directory::new();
    let mut doc = document(&directory);
    doc.messages.push(Value::object([
        ("role", Value::string("tool")),
        ("tool_call_id", Value::string("fast")),
        ("content", Value::string(r#"{"error":"write failed"}"#)),
    ]));
    doc.pending.batch = vec!["slow".into(), "later".into()];
    doc.pending.completed = vec![receipt(
        "slow",
        Value::object([("exit_code", Value::number(7))]),
        Value::Null,
    )];
    let mut recovered = Document::parse(&doc.value()).unwrap();
    assert!(recovered.recover());
    assert_eq!(recovered.messages[3], doc.messages[3]);
    assert_eq!(
        recovered.messages[4].get("is_error"),
        Some(&Value::Bool(true))
    );
}

#[test]
fn recovered_command_keeps_its_error_flag_when_the_exit_code_key_is_masked() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut doc = document(&directory);
    doc.messages[2] = Value::object([
        ("role", Value::string("assistant")),
        ("content", Value::Null),
        (
            "tool_calls",
            Value::Array(vec![
                stored_tool_call(
                    "bad",
                    "bash",
                    Value::object([("command", Value::string("test -f absent"))]),
                ),
                stored_tool_call(
                    "ok",
                    "bash",
                    Value::object([("command", Value::string("printf ok"))]),
                ),
            ]),
        ),
    ]);
    let redactor = Redactor::new("exit_code".into());
    let archive = archive(&doc, redactor.clone());
    let handle = Handle::new(store, doc, redactor);
    let context = crate::context::Context::default();
    handle
        .checkpoint(
            &archive,
            0,
            &context,
            true,
            Stage::ToolBatch(vec!["bad".into(), "ok".into()]),
        )
        .unwrap();
    let mut bad = receipt(
        "bad",
        Value::object([("exit_code", Value::number(1))]),
        Value::Null,
    );
    if let Value::Object(fields) = &mut bad {
        fields.insert("failed".into(), Value::Bool(true));
    }
    handle
        .checkpoint(&archive, 0, &context, true, Stage::ToolBatchResult(bad))
        .unwrap();
    let mut ok = receipt(
        "ok",
        Value::object([("exit_code", Value::number(0))]),
        Value::Null,
    );
    if let Value::Object(fields) = &mut ok {
        fields.insert("failed".into(), Value::Bool(false));
    }
    handle
        .checkpoint(&archive, 0, &context, true, Stage::ToolBatchResult(ok))
        .unwrap();
    let mut interrupted = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(interrupted.pending.completed.len(), 2);
    assert!(!interrupted.value().encode().contains("exit_code"));
    assert!(interrupted.recover());
    for (id, expected_error) in [("bad", true), ("ok", false)] {
        let recovered = interrupted
            .messages
            .iter()
            .find(|m| m.get("tool_call_id").and_then(Value::as_str) == Some(id))
            .unwrap();
        assert_eq!(recovered.get("is_error").is_some(), expected_error, "{id}");
    }
}

#[test]
fn batch_receipt_is_redacted_before_its_checkpoint() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let doc = document(&directory);
    let redactor = Redactor::new("fixture-secret".into());
    let archive = archive(&doc, redactor.clone());
    let handle = Handle::new(store, doc, redactor);
    let context = crate::context::Context::default();
    handle
        .checkpoint(
            &archive,
            0,
            &context,
            true,
            Stage::ToolBatch(vec!["slow".into(), "fast".into()]),
        )
        .unwrap();
    handle
        .checkpoint(
            &archive,
            0,
            &context,
            true,
            Stage::ToolBatchResult(receipt(
                "fast",
                Value::object([("output", Value::string("fixture-secret"))]),
                Value::Null,
            )),
        )
        .unwrap();
    let saved = handle.store().fixture_load(&handle.id()).unwrap();
    assert!(
        !saved.pending.completed[0]
            .encode()
            .contains("fixture-secret")
    );
    assert_eq!(
        saved.pending.completed[0]
            .get("result")
            .and_then(|result| result.get("output"))
            .and_then(Value::as_str),
        Some("[redacted]")
    );
    assert!(saved.pending.reads.is_empty());
}

#[cfg(windows)]
#[test]
fn failed_result_checkpoint_rolls_back_the_staged_receipt() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let doc = document(&directory);
    let redactor = Redactor::empty();
    let archive = archive(&doc, redactor.clone());
    let handle = Handle::new(store, doc, redactor);
    let context = crate::context::Context::default();
    handle
        .checkpoint(
            &archive,
            0,
            &context,
            true,
            Stage::ToolBatch(vec!["slow".into(), "fast".into()]),
        )
        .unwrap();
    let journal = handle.store().journal_path(&handle.id());
    let original = std::fs::metadata(&journal).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&journal, readonly).unwrap();
    let error = handle
        .checkpoint(
            &archive,
            0,
            &context,
            true,
            Stage::ToolBatchResult(receipt("fast", Value::object([]), Value::Null)),
        )
        .unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    assert!(handle.snapshot().pending.completed.is_empty());
    std::fs::set_permissions(&journal, original).unwrap();
    let saved = handle.store().fixture_load(&handle.id()).unwrap();
    assert!(saved.pending.completed.is_empty());
    assert!(saved.pending.reads.is_empty());
}

#[test]
fn malformed_or_missing_batch_fields_are_rejected() {
    let directory = Directory::new();
    let mut doc = document(&directory);
    doc.pending.batch = vec!["slow".into(), "fast".into()];
    let mut incomplete = doc.value();
    if let Value::Object(fields) = &mut incomplete
        && let Some(Value::Object(pending)) = fields.get_mut("pending")
    {
        pending.remove("batch");
        pending.remove("completed");
    }
    assert!(Document::parse(&incomplete).is_err());

    doc.pending.completed = vec![receipt("later", Value::object([]), Value::Null)];
    assert!(Document::parse(&doc.value()).is_err());
    doc.pending.completed = vec![receipt("fast", Value::string("wrong"), Value::Null)];
    assert!(Document::parse(&doc.value()).is_err());
    doc.pending.completed = vec![receipt("fast", Value::object([]), Value::Null); 2];
    assert!(Document::parse(&doc.value()).is_err());
    doc.pending.completed.clear();
    doc.pending.batch = vec!["slow".into(), "slow".into()];
    assert!(Document::parse(&doc.value()).is_err());
    doc.pending.batch = vec!["slow".into(), "fast".into()];
    doc.pending.reads = vec!["fast".into()];
    assert!(Document::parse(&doc.value()).is_err());
}
