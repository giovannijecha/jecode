use super::{autosave::SAVE_INTERVAL, *};
use crate::{
    agent::Agent, auth, backend::openrouter::OpenRouter, effort::Effort, json::Value,
    sessions::Draft, test_support::Directory, tools::Tools,
};
use std::{fs, sync::mpsc, time::Duration};

fn fixture() -> (Directory, Directory, Handle) {
    let home = Directory::new();
    let directory = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut document = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::High,
    )
    .unwrap();
    for (role, content) in [("system", "fixture system"), ("user", "saved request")] {
        document.messages.push(Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(content)),
        ]));
    }
    let handle = Handle::new(store, document, Redactor::new("fixture-key".into()));
    (home, directory, handle)
}

#[test]
fn repeated_capture_keeps_staged_input_and_skips_unchanged_redaction() {
    let (_home, _directory, handle) = fixture();
    let staged = crate::attachments::Attachment {
        id: "att-123-1-0".into(),
        name: "example.txt".into(),
        media: "text/plain".into(),
        size: 3,
        width: None,
        height: None,
        pages: None,
    };
    handle.input(Input {
        staged: vec![staged.clone()],
        ..Input::default()
    });
    let input = Input {
        draft: super::super::Draft {
            text: "fixture-key draft".into(),
            cursor: "fixture-key draft".len(),
            ..Default::default()
        },
        ..Input::default()
    };
    handle.capture_input(input.clone());
    let revision = handle.0.live.lock().unwrap().revision;
    handle.capture_input(input);
    assert_eq!(handle.0.live.lock().unwrap().revision, revision);
    let saved = handle.input_snapshot();
    assert_eq!(saved, handle.snapshot().input);
    assert_eq!(saved.staged, [staged]);
    assert!(!saved.draft.text.contains("fixture-key"));
}

#[test]
fn resumed_validation_counts_the_existing_prefix_and_checks_new_records() {
    let (_home, _directory, handle) = fixture();
    handle.flush().unwrap();
    let (store, id) = (handle.store(), handle.id());
    drop(handle);
    let (resumed, _) =
        Handle::prepare_resume(store, &id, Redactor::new("fixture-key".into())).unwrap();
    {
        let mut live = resumed.0.live.lock().unwrap();
        assert_eq!(live.validated.prompts, 1);
        live.document.messages.push(Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string("unmatched")),
            ("content", Value::string("{}")),
        ]));
    }
    assert!(
        resumed
            .flush()
            .unwrap_err()
            .contains("Invalid message role or tool result")
    );
    assert_eq!(resumed.0.live.lock().unwrap().validated.prompts, 1);
}

#[test]
fn composer_capture_can_proceed_while_a_save_waits_for_disk_access() {
    let (_home, _directory, handle) = fixture();
    let io = handle.0.io.lock().unwrap();
    let (started, running) = mpsc::channel();
    let writer = handle.clone();
    let save = std::thread::spawn(move || {
        started.send(()).unwrap();
        writer.flush().unwrap();
    });
    running.recv().unwrap();
    let (done, captured) = mpsc::channel();
    let editor = handle.clone();
    let capture = std::thread::spawn(move || {
        editor.capture_input(Input {
            draft: super::super::Draft {
                text: "last edit".into(),
                cursor: 9,
                ..Default::default()
            },
            ..Input::default()
        });
        done.send(()).unwrap();
    });
    let completed_while_io_is_busy = captured.recv_timeout(Duration::from_secs(2)).is_ok();
    drop(io);
    capture.join().unwrap();
    save.join().unwrap();
    assert!(completed_while_io_is_busy);
    handle.flush().unwrap();
    let recovered = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(recovered.input.draft.text, "last edit");
}

#[test]
fn periodic_streaming_save_does_not_wait_for_disk_and_final_flush_recovers_it() {
    let (_home, _directory, handle) = fixture();
    handle.flush().unwrap();
    handle.partial("first prefix").unwrap();
    handle.0.live.lock().unwrap().dirty = Some(Instant::now() - SAVE_INTERVAL);
    let io = handle.0.io.lock().unwrap();
    let (done, received) = mpsc::channel();
    let streaming = handle.clone();
    let worker = std::thread::spawn(move || {
        let result = streaming.partial("streamed response");
        done.send(result).unwrap();
    });
    let result = received.recv_timeout(Duration::from_secs(2));
    drop(io);
    worker.join().unwrap();
    result
        .expect("streaming must not wait for disk I/O")
        .unwrap();
    handle.flush().unwrap();
    let recovered = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(recovered.pending.partial, "streamed response");
}

#[test]
fn background_save_is_polled_without_waiting_and_exit_flushes_the_last_edit() {
    let (_home, _directory, handle) = fixture();
    handle.capture_input(Input {
        draft: super::super::Draft {
            text: "early edit".into(),
            cursor: 10,
            ..Default::default()
        },
        ..Input::default()
    });
    handle.0.live.lock().unwrap().dirty = Some(Instant::now() - SAVE_INTERVAL);
    let io = handle.0.io.lock().unwrap();
    assert!(!handle.flush_due_background().unwrap());
    handle.capture_input(Input {
        draft: super::super::Draft {
            text: "final edit".into(),
            cursor: 10,
            ..Default::default()
        },
        ..Input::default()
    });
    drop(io);
    handle.flush().unwrap();
    let recovered = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(recovered.input.draft.text, "final edit");
}

#[test]
fn failed_background_save_reports_error_and_keeps_the_latest_edit_for_retry() {
    let (_home, _directory, handle) = fixture();
    handle.flush().unwrap();
    let path = handle.store().journal_path(&handle.id());
    let original = std::fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&path, readonly).unwrap();
    handle.capture_input(Input {
        draft: super::super::Draft {
            text: "retry me".into(),
            cursor: 8,
            ..Default::default()
        },
        ..Input::default()
    });
    let (wake, completed) = mpsc::channel();
    handle.on_autosave_complete(move || {
        let _ = wake.send(());
    });
    let now = Instant::now();
    handle.0.live.lock().unwrap().dirty = Some(now - SAVE_INTERVAL);
    assert_eq!(handle.autosave_deadline(now), Some(now));
    let io = handle.0.io.lock().unwrap();
    assert!(!handle.flush_due_background().unwrap());
    assert_eq!(handle.autosave_deadline(now), None, "no timer while saving");
    drop(io);
    completed.recv_timeout(Duration::from_secs(2)).unwrap();
    let now = Instant::now();
    assert_eq!(handle.autosave_deadline(now), Some(now));
    let error = handle.flush_due_background().unwrap_err();
    assert!(error.contains("read-only"));
    assert!(handle.0.live.lock().unwrap().dirty.is_some());
    std::fs::set_permissions(&path, original).unwrap();
    handle.flush().unwrap();
    assert_eq!(
        handle
            .store()
            .fixture_load(&handle.id())
            .unwrap()
            .input
            .draft
            .text,
        "retry me"
    );
}

const RENEWED: &str = "renewed-fixture-access";

fn save_account(home: &Directory, access: &str) {
    auth::anthropic::Store::fixture_account(home.path().to_path_buf(), access).unwrap();
}

fn account_fixture() -> (Directory, Directory, Agent, Handle) {
    let home = Directory::new();
    let project = Directory::new();
    save_account(&home, "old-fixture-access");
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.use_account_mask(auth::AccountMask::new(home.path(), &mut std::io::sink()).unwrap());
    agent.enable_sessions(home.path()).unwrap();
    agent
        .archive()
        .messages
        .lock()
        .unwrap()
        .push(Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Earlier request")),
        ]));
    agent.save_session().unwrap();
    let handle = agent.sessions().unwrap();
    (home, project, agent, handle)
}

fn credential_input(token: &str) -> Input {
    Input {
        draft: Draft {
            text: format!("{token} β draft"),
            cursor: token.len() + " β".len(),
            ..Default::default()
        },
        queued: vec![format!("queued {token}").into()],
        ..Default::default()
    }
}

fn run_autosave(handle: &Handle) -> Result<bool, String> {
    let (wake, completed) = mpsc::channel();
    handle.on_autosave_complete(move || {
        let _ = wake.send(());
    });
    // Expire the debounce without a second input event or a synchronous flush.
    handle.0.live.lock().unwrap().dirty = Some(Instant::now() - SAVE_INTERVAL);
    assert!(!handle.flush_due_background().unwrap());
    completed.recv_timeout(Duration::from_secs(10)).unwrap();
    handle.flush_due_background()
}

#[test]
fn idle_autosave_masks_rotated_credentials_in_draft_and_queue() {
    let (home, _project, _agent, handle) = account_fixture();
    let store = handle.store();
    let id = handle.id();
    save_account(&home, RENEWED);
    let input = credential_input(RENEWED);
    handle.capture_input(input.clone());
    assert_eq!(
        handle.input_snapshot(),
        input,
        "capture does no account I/O"
    );
    assert!(run_autosave(&handle).unwrap());
    let journal = fs::read_to_string(store.journal_path(&id)).unwrap();
    assert!(!journal.contains(RENEWED), "autosave wrote a rotated token");
    let expected = credential_input("[redacted]");
    assert_eq!(store.fixture_load(&id).unwrap().input, expected);
    assert_eq!(handle.input_snapshot(), expected);
}

#[test]
fn idle_autosave_defers_input_when_the_account_inventory_cannot_be_read() {
    let (home, _project, _agent, handle) = account_fixture();
    let store = handle.store();
    let path = store.journal_path(&handle.id());
    let before = fs::read(&path).unwrap();
    save_account(&home, RENEWED);
    let accounts = home.path().join("accounts/anthropic");
    let available = accounts.with_file_name("anthropic-available");
    fs::rename(&accounts, &available).unwrap();
    fs::write(&accounts, b"not a directory").unwrap();

    let input = credential_input(RENEWED);
    handle.capture_input(input.clone());
    let started = Instant::now();
    let error = run_autosave(&handle).unwrap_err();
    assert!(error.contains("Could not check for renewed account credentials"));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(handle.input_snapshot(), input);
    assert!(handle.autosave_deadline(Instant::now()).unwrap() >= started + SAVE_INTERVAL);

    fs::remove_file(&accounts).unwrap();
    fs::rename(available, accounts).unwrap();
    assert!(run_autosave(&handle).unwrap());
    let journal = fs::read_to_string(path).unwrap();
    assert!(!journal.contains(RENEWED));
    assert_eq!(
        store.fixture_load(&handle.id()).unwrap().input,
        credential_input("[redacted]"),
    );
}

#[test]
fn transferred_and_resumed_drafts_keep_masking_their_preview() {
    let (home, _project, mut agent, source) = account_fixture();
    let store = source.store();
    let source_id = source.id();
    let input = Input {
        draft: Draft::from_prompt("carry this draft".into()),
        ..Default::default()
    };
    source.capture_input(input.clone());
    agent
        .start_new("fixture/model".into(), Effort::High)
        .unwrap();
    let transferred = agent.sessions().unwrap();
    let id = transferred.id();
    assert_eq!(store.fixture_load(&id).unwrap().input, input);
    assert!(!store.fixture_load(&source_id).unwrap().input.meaningful());
    drop(source);

    let check = |handle: &Handle, prefix: &str| {
        // The summary preview would cut off the token before its end if it
        // were made from the unmasked draft and then redacted.
        let token = format!("{prefix}{}", "x".repeat(128));
        save_account(&home, &token);
        handle.capture_input(credential_input(&token));
        assert!(run_autosave(handle).unwrap());
        let raw = fs::read_to_string(store.journal_path(&id)).unwrap();
        assert!(!raw.contains(prefix));
        let summary = fs::read_to_string(store.summary_path(&id)).unwrap();
        assert_eq!(
            crate::json::parse(&summary)
                .unwrap()
                .get("preview")
                .and_then(Value::as_str),
            Some("[redacted] β draft"),
        );
    };
    check(&transferred, "after-new-fixture-access");
    drop(transferred);
    agent.resume(&source_id).unwrap();
    agent.resume(&id).unwrap();
    check(
        &agent.sessions().unwrap(),
        "after-resume-fixture-access-longer",
    );
}

#[test]
fn background_saves_reuse_one_thread_that_never_keeps_the_session_open() {
    let (_home, _directory, handle) = fixture();
    for text in ["first", "second", "third"] {
        handle.capture_input(Input {
            draft: super::super::Draft {
                text: text.into(),
                cursor: text.len(),
                ..Default::default()
            },
            ..Input::default()
        });
        handle.0.live.lock().unwrap().dirty = Some(Instant::now() - SAVE_INTERVAL);
        assert!(!handle.flush_due_background().unwrap());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.flush_due_background().unwrap() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
    assert_eq!(handle.0.autosave.threads(), 1);
    let recovered = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(recovered.input.draft.text, "third");
    let autosave = Arc::clone(&handle.0.autosave);
    let shared = Arc::downgrade(&handle.0);
    drop(handle);
    assert!(shared.upgrade().is_none(), "the thread holds no session");
    // The stopped thread drops its own reference to the autosave state.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Arc::strong_count(&autosave) > 1 {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn a_checkpoint_waiting_for_disk_access_leaves_the_history_free() {
    let (_home, _directory, handle) = fixture();
    let document = handle.snapshot();
    let archive = crate::export::Archive {
        backend: "openrouter".into(),
        model: "fixture/model".into(),
        directory: document.directory.clone(),
        messages: Arc::new(Mutex::new(document.messages.clone())),
        redactor: Redactor::new("fixture-key".into()),
        effort: Effort::High,
        events: Arc::new(Mutex::new(vec![])),
    };
    let io = handle.0.io.lock().unwrap();
    let (writer, history) = (handle.clone(), archive.clone());
    let checkpoint = std::thread::spawn(move || {
        writer.checkpoint(
            &history,
            0,
            &crate::context::Context::default(),
            true,
            Stage::Begin,
        )
    });
    std::thread::sleep(Duration::from_millis(50));
    let free = archive.messages.try_lock().is_ok() && archive.events.try_lock().is_ok();
    drop(io);
    checkpoint.join().unwrap().unwrap();
    assert!(free, "the history stays free while the save waits");
    assert!(handle.snapshot().pending.active);
}
