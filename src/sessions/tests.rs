use super::*;
use crate::{
    effort::Effort,
    json::{self, Value},
    redact::Redactor,
    test_support::{Directory, stored_tool_call},
};
use std::fs;

fn message(role: &str, text: &str) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("content", Value::string(text)),
    ])
}

#[test]
fn an_absent_model_is_valid_only_for_an_unexecuted_draft() {
    let directory = Directory::new();
    let mut draft = Document::new(
        directory.path().to_path_buf(),
        String::new(),
        Effort::Default,
    )
    .unwrap();
    draft.messages = vec![message("system", "Fixture")];
    assert!(Document::parse(&draft.value()).unwrap().model.is_none());
    draft.messages.push(message("user", "Request"));
    assert!(Document::parse(&draft.value()).is_err());
    draft.messages.truncate(1);
    draft.pending.active = true;
    assert!(Document::parse(&draft.value()).is_err());
    draft.pending.active = false;
    draft.model = Some("unconfigured".into());
    draft
        .messages
        .push(message("user", "Request to an explicitly selected model"));
    assert_eq!(
        Document::parse(&draft.value()).unwrap().model.as_deref(),
        Some("unconfigured")
    );
}
fn document(directory: &Directory) -> Document {
    let mut document = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::High,
    )
    .unwrap();
    document.messages = vec![
        message("system", "fixture system"),
        message("user", "First request"),
        message("assistant", "Answer"),
    ];
    document
}
fn store(home: &Directory, directory: &Directory) -> Store {
    Store::new(home.path().to_path_buf(), directory.path()).unwrap()
}

#[test]
fn folder_scope_explicit_load_and_exclusive_writer_survive_restart() {
    let home = Directory::new();
    let a = Directory::new();
    let b = Directory::new();
    let store_a = store(&home, &a);
    let store_b = store(&home, &b);
    let doc = document(&a);
    let lease = store_a.acquire(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    assert_eq!(store_a.list().unwrap().sessions.len(), 1);
    assert!(store_b.list().unwrap().sessions.is_empty());
    assert!(store_b.load(&doc.id).is_err());
    assert!(store_a.acquire(&doc.id).is_err());
    drop(lease);
    let (handle, _) = Handle::open(
        store_a.clone(),
        &doc.id,
        Redactor::new("fixture-key".into()),
    )
    .unwrap();
    assert_eq!(handle.snapshot().messages, doc.messages);
    assert_eq!(handle.snapshot().effort, Effort::High);
    assert!(
        Handle::open(
            store_a.clone(),
            &doc.id,
            Redactor::new("fixture-key".into())
        )
        .is_err()
    );
    drop(handle);
    assert!(store_a.acquire(&doc.id).is_ok());
    assert!(store_a.load("../config").is_err());
}

#[cfg(windows)]
#[test]
fn canonical_folder_aliases_share_the_same_session_scope() {
    let home = Directory::new();
    let directory = Directory::new();
    let original = store(&home, &directory);
    let alias = std::path::PathBuf::from(directory.path().to_string_lossy().to_uppercase());
    let alias = Store::new(home.path().to_path_buf(), &alias).unwrap();
    let doc = document(&directory);
    original.acquire(&doc.id).unwrap().save(&doc).unwrap();
    assert_eq!(alias.list().unwrap().sessions.len(), 1);
    assert!(alias.load(&doc.id).is_ok());
}

#[test]
fn interrupted_tool_is_unknown_unstarted_calls_are_not_executed_and_partial_is_display_only() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let mut doc = document(&directory);
    doc.messages.pop();
    doc.messages.push(Value::object([
        ("role", Value::string("assistant")),
        ("content", Value::Null),
        (
            "tool_calls",
            Value::Array(vec![
                stored_tool_call(
                    "started",
                    "write",
                    Value::object([
                        ("path", Value::string("a.txt")),
                        ("content", Value::string("must not execute")),
                    ]),
                ),
                stored_tool_call(
                    "unstarted",
                    "bash",
                    Value::object([("command", Value::string("must not execute"))]),
                ),
            ]),
        ),
    ]));
    doc.pending = Pending {
        active: true,
        tool: Some("started".into()),
        partial: "incomplete response".into(),
        ..Pending::default()
    };
    let lease = store.acquire(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, status) =
        Handle::open(store, &doc.id, Redactor::new("fixture-key".into())).unwrap();
    let recovered = handle.snapshot();
    assert!(status.contains("Interrupted"));
    assert!(!directory.path().join("a.txt").exists());
    let unknown = json::parse(
        recovered.messages[3]
            .get("content")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let unstarted = json::parse(
        recovered.messages[4]
            .get("content")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        unknown.get("outcome").and_then(Value::as_str),
        Some("unknown")
    );
    assert!(
        unknown
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains("affected services"))
    );
    assert_eq!(
        unstarted.get("outcome").and_then(Value::as_str),
        Some("not_executed")
    );
    assert!(
        !Value::Array(recovered.messages.clone())
            .encode()
            .contains("incomplete response")
    );
    assert!(recovered.records().iter().any(
        |record| matches!(record, Record::Text { text, .. } if text == "incomplete response")
    ));
    assert!(!recovered.pending.active);
    drop(handle);
}

#[test]
fn queue_and_withdrawn_edit_recover_in_order_without_losing_the_prior_draft() {
    let mut input = Input {
        question: None,
        staged: vec![],
        draft: Draft {
            text: "edited latest".into(),
            cursor: 3,
            ..Default::default()
        },
        queued: vec!["first queued".into(), "second queued".into()],
        paused: Some(Draft {
            text: "already paused".into(),
            cursor: 7,
            ..Default::default()
        }),
        previous: Some(Draft {
            text: "earlier draft".into(),
            cursor: 2,
            ..Default::default()
        }),
        history: vec!["last prompt".into(), "  /help".into(), "  prompt".into()],
    };
    let saved_before_recovery = input.clone();
    input.recover();
    assert_eq!(input.draft.text, "earlier draft");
    assert_eq!(input.draft.cursor, 2);
    let joined = "first queued\n\nsecond queued\n\nalready paused\n\nedited latest";
    assert_eq!(
        input.paused,
        Some(Draft {
            text: joined.into(),
            cursor: joined.len(),
            ..Default::default()
        })
    );
    assert_eq!(input.history, ["last prompt", "  prompt"]);
    assert!(input.queued.is_empty());
    assert!(input.previous.is_none());
    let recovered = input.clone();
    input.recover();
    assert_eq!(input, recovered);
    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let mut doc = document(&directory);
    doc.input = saved_before_recovery;
    let lease = store.acquire(&doc.id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) =
        Handle::open(store.clone(), &doc.id, Redactor::new("fixture-key".into())).unwrap();
    let saved = handle.snapshot();
    assert!(saved.input.queued.is_empty());
    assert!(saved.input.previous.is_none());
    assert_eq!(saved.input.draft, recovered.draft);
    assert_eq!(saved.input.paused, recovered.paused);
    assert_eq!(saved.input.history, ["last prompt", "  prompt"]);
    drop(handle);
    let (handle, _) = Handle::open(store, &doc.id, Redactor::new("fixture-key".into())).unwrap();
    assert_eq!(handle.snapshot().input.paused, recovered.paused);
}

#[test]
fn a_saved_paused_draft_round_trips_and_recovery_joins_pending_input() {
    let directory = Directory::new();
    let mut doc = document(&directory);
    doc.input.paused = Some(Draft {
        text: "same 🙂".into(),
        cursor: "same ".len(),
        ..Default::default()
    });
    assert_eq!(
        Document::parse(&doc.value()).unwrap().input.paused,
        doc.input.paused
    );

    let Value::Object(mut saved) = doc.value() else {
        unreachable!()
    };
    let Value::Object(input) = saved.get_mut("input").unwrap() else {
        unreachable!()
    };
    input.insert("paused".into(), Value::Null);
    let mut parsed = Document::parse(&Value::Object(saved)).unwrap();
    assert!(parsed.input.paused.is_none());
    parsed.input.queued = vec!["same 🙂".into(), "same 🙂".into()];
    parsed.input.draft = Draft {
        text: "withdrawn".into(),
        cursor: 4,
        ..Default::default()
    };
    parsed.input.previous = Some(Draft {
        text: "original".into(),
        cursor: 1,
        ..Default::default()
    });
    parsed.recover();
    assert_eq!(parsed.input.draft.text, "original");
    assert_eq!(parsed.input.draft.cursor, 1);
    let paused = parsed.input.paused.unwrap();
    assert_eq!(paused.text, "same 🙂\n\nsame 🙂\n\nwithdrawn");
    assert_eq!(paused.cursor, paused.text.len());
}

#[test]
fn identical_pending_inputs_join_once_and_recovery_is_stable() {
    let mut input = Input {
        draft: Draft {
            text: "repeat".into(),
            cursor: 2,
            ..Default::default()
        },
        queued: vec!["repeat".into(), "repeat".into(), "repeat".into()],
        paused: Some(Draft {
            text: "repeat".into(),
            cursor: 1,
            ..Default::default()
        }),
        ..Input::default()
    };
    input.recover();
    assert_eq!(input.draft.text, "repeat");
    assert_eq!(
        input.paused.as_ref().unwrap().text,
        ["repeat"; 4].join("\n\n")
    );
    let once = input.clone();
    input.recover();
    assert_eq!(input, once);
}

#[test]
fn a_new_session_cannot_replace_an_existing_identifier() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let doc = document(&directory);
    store.acquire(&doc.id).unwrap().save(&doc).unwrap();
    let mut conflicting = doc.clone();
    conflicting.messages[1] = message("user", "Must not replace saved work");
    let handle = Handle::new(
        store.clone(),
        conflicting,
        Redactor::new("fixture-key".into()),
    );
    assert!(handle.flush().unwrap_err().contains("already exists"));
    assert_eq!(store.load(&doc.id).unwrap().0.messages, doc.messages);
}

#[test]
fn invalid_context_cursor_scope_and_future_format_are_rejected() {
    let directory = Directory::new();
    let doc = document(&directory);
    for (field, value) in [
        ("format_version", Value::number(1)),
        ("format_version", Value::number(3)),
        ("compatible_from", Value::number(999)),
        ("id", Value::string("../bad")),
    ] {
        let Value::Object(mut value_doc) = doc.value() else {
            unreachable!()
        };
        value_doc.insert(field.into(), value);
        assert!(Document::parse(&Value::Object(value_doc)).is_err());
    }
    let mut invalid = doc.clone();
    invalid.input.draft = Draft {
        text: "è".into(),
        cursor: 1,
        ..Default::default()
    };
    assert!(Document::parse(&invalid.value()).is_err());
    invalid = doc.clone();
    invalid.input.paused = Some(Draft {
        text: "è".into(),
        cursor: 1,
        ..Default::default()
    });
    assert!(Document::parse(&invalid.value()).is_err());
    invalid = doc.clone();
    invalid.messages.push(Value::object([
        ("role", Value::string("tool")),
        ("tool_call_id", Value::string("unpaired")),
        ("content", Value::string("{}")),
    ]));
    assert!(Document::parse(&invalid.value()).is_err());
}

#[test]
fn input_redaction_keeps_utf8_cursor_valid_and_never_stores_the_key() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let key = "fixture-secret-long-key";
    let doc = document(&directory);
    let id = doc.id.clone();
    let handle = Handle::new(store.clone(), doc, Redactor::new(key.into()));
    let text = format!("{key} è draft");
    let cursor = format!("{key} è").len();
    handle.input(Input {
        draft: Draft {
            text,
            cursor,
            ..Default::default()
        },
        ..Input::default()
    });
    handle.flush().unwrap();
    let saved = fs::read_to_string(store.journal_path(&id)).unwrap();
    assert!(!saved.contains(key));
    let doc = store.fixture_load(&id).unwrap();
    assert_eq!(
        &doc.input.draft.text[..doc.input.draft.cursor],
        "[redacted] è"
    );
    let text = format!("è {key} after");
    handle.input(Input {
        draft: Draft {
            text,
            cursor: "è ".len() + 15,
            ..Default::default()
        },
        ..Input::default()
    });
    handle.flush().unwrap();
    let doc = store.fixture_load(&id).unwrap();
    assert_eq!(
        &doc.input.draft.text[..doc.input.draft.cursor],
        "è [redacted]"
    );
    handle.input(Input {
        paused: Some(Draft {
            text: format!("before {key} after"),
            cursor: format!("before {key}").len(),
            ..Default::default()
        }),
        ..Input::default()
    });
    handle.flush().unwrap();
    let saved = fs::read_to_string(store.journal_path(&id)).unwrap();
    assert!(!saved.contains(key));
    let doc = store.fixture_load(&id).unwrap();
    assert_eq!(
        &doc.input.paused.as_ref().unwrap().text[..doc.input.paused.as_ref().unwrap().cursor],
        "before [redacted]"
    );
}

#[test]
fn opening_a_session_redacts_saved_context_text() {
    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let mut doc = document(&directory);
    doc.context.summary = "Continue fixture-key work".into();
    doc.context.skill_references = "skill:fixture-key".into();
    doc.context.states = vec![
        crate::context::RequestState {
            before: 2,
            text: format!(
                "{}\n\nProject rule: fixture-key",
                crate::context::SNAPSHOT_HEADER
            ),
        },
        crate::context::RequestState {
            before: 2,
            text: "Working reference: fixture-key".into(),
        },
    ];
    let id = doc.id.clone();
    let lease = store.acquire(&id).unwrap();
    lease.save(&doc).unwrap();
    drop(lease);
    let (handle, _) =
        Handle::open(store.clone(), &id, Redactor::new("fixture-key".into())).unwrap();
    let saved = handle.snapshot();
    assert_eq!(saved.context.summary, "Continue [redacted] work");
    assert_eq!(saved.context.skill_references, "skill:[redacted]");
    for state in &saved.context.states {
        assert!(!state.text.contains("fixture-key"));
        assert!(state.text.contains("[redacted]"));
    }
    assert!(
        saved
            .context
            .project(&saved.messages, saved.compatible_from)
            .iter()
            .all(|message| !message.encode().contains("fixture-key"))
    );
    drop(handle);
    let resumed = store.fixture_load(&id).unwrap();
    assert_eq!(resumed.context.states, saved.context.states);
}

#[test]
fn retired_objective_metadata_is_inert_and_new_checkpoints_omit_it() {
    let directory = Directory::new();
    let mut doc = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.messages = vec![
        message("system", "Fixture"),
        message("user", "Read the notes"),
    ];
    let mut value = doc.value();
    if let Value::Object(fields) = &mut value {
        assert!(!fields.contains_key("goal"));
        fields.insert(
            "goal".into(),
            json::parse(r#"{"status":"active","objective":"Retired objective"}"#).unwrap(),
        );
    }
    let reopened = Document::parse(&value).unwrap();
    assert_eq!(reopened.messages, doc.messages);
    assert_eq!(reopened.value(), doc.value());
}
