use super::persistence::resume;
use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    sessions::{Draft, Input},
    test_support::{Directory, HttpFixture, completion},
    tools::Tools,
};
use std::io::Cursor;

fn agent(directory: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent
        .enable_sessions(&directory.path().join(".jecode"))
        .unwrap();
    agent
}
fn config(directory: &Directory) -> SessionConfig {
    SessionConfig {
        store: Store::new(directory.path().join(".jecode")),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/default".into()).unwrap(),
    }
}

#[test]
fn plain_resume_directs_saved_attachment_drafts_to_fullscreen_composer() {
    use crate::attachments::Prompt;

    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let first = agent(&directory, &fixture.endpoint);
    let handle = first.sessions().unwrap();
    let pool = handle.store().attachments();
    let image = pool
        .import_bytes("saved.png", &crate::attachments::tests::png(2, 2))
        .unwrap();
    let file = pool.import_bytes("notes.txt", b"saved notes").unwrap();
    handle.input(Input {
        draft: Draft::from_prompt(Prompt::new("explain".into(), vec![image.clone()])),
        paused: Some(Draft::from_prompt(Prompt::new(
            "read".into(),
            vec![file.clone()],
        ))),
        ..Input::default()
    });
    handle.flush().unwrap();
    let id = handle.id();
    drop(handle);
    drop(first);

    let mut current = agent(&directory, &fixture.endpoint);
    let mut output = Vec::new();
    let mut status = Vec::new();
    chat_with_resume(
        &mut current,
        &mut config(&directory),
        &mut Cursor::new("/exit\n"),
        &mut output,
        &mut status,
        Some(id),
        Vec::new(),
        &Default::default(),
    )
    .unwrap();
    let rendered = String::from_utf8(output).unwrap();
    assert!(rendered.contains("explain [1# Image]"));
    assert!(rendered.contains("read [1# File: notes.txt]"));
    assert!(rendered.contains("Paused draft (not sent; open in the fullscreen composer to review or send):\nread [1# File: notes.txt]"));
    assert!(rendered.contains("open in the fullscreen composer to review or send"));
    assert!(!rendered.contains("/attach"));
    assert!(!rendered.contains(crate::attachments::MARKER));
    assert!(fixture.finish().is_empty());
    let saved = current.sessions().unwrap().snapshot().input;
    assert_eq!(saved.draft.attachments, vec![image]);
    assert_eq!(saved.paused.unwrap().attachments, vec![file]);
}

#[test]
fn plain_resume_restores_history_and_displays_unsent_text_without_calling_the_provider() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Retained plain answer", vec![]))]);
    let mut first = agent(&directory, &fixture.endpoint);
    first
        .run_turn("Plain original request", &mut |_| Ok(()))
        .unwrap();
    let handle = first.sessions().unwrap();
    handle.input(Input {
        draft: Draft {
            text: "unsent plain draft".into(),
            cursor: 2,
            ..Default::default()
        },
        queued: vec!["queued plain request".into()],
        ..Input::default()
    });
    handle.flush().unwrap();
    let id = handle.id();
    drop(handle);
    drop(first);
    assert_eq!(fixture.finish().len(), 1);
    let mut current = agent(&directory, "http://127.0.0.1:1/chat/completions");
    let mut output = vec![];
    let mut status = vec![];
    chat_with_resume(
        &mut current,
        &mut config(&directory),
        &mut Cursor::new("/help\n/export\n/new\n/exit\n"),
        &mut output,
        &mut status,
        Some(id.clone()),
        Vec::new(),
        &Default::default(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Retained plain answer"));
    assert!(output.contains("Recovered draft (not sent"));
    assert!(
        output
            .contains("Recovered draft (not sent; copy/edit before sending):\nunsent plain draft")
    );
    assert!(
        output.contains("Paused draft (not sent; copy/edit before sending):\nqueued plain request")
    );
    assert!(!output.contains("queued plain request\n\nunsent plain draft"));
    assert!(output.contains("/resume"));
    assert!(!output.contains("isolated-fixture-key"));
    assert_eq!(current.archive().messages.lock().unwrap().len(), 1);
    assert_eq!(current.model(), "fixture/default");
    assert_ne!(current.sessions().unwrap().id(), id);
    let input = current.sessions().unwrap().snapshot().input;
    assert_eq!(input.draft.text, "unsent plain draft");
    assert_eq!(input.paused.unwrap().text, "queued plain request");
    assert!(input.queued.is_empty());
    let export = std::fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("JECODE-SESSION-")
        })
        .unwrap();
    assert!(
        std::fs::read_to_string(export.path())
            .unwrap()
            .contains("Retained plain answer")
    );
}

#[test]
fn cancelling_plain_selection_keeps_the_new_context() {
    let directory = Directory::new();
    let mut first = agent(&directory, "http://127.0.0.1:1/chat/completions");
    first.prepare_turn("A saved conversation").unwrap();
    drop(first);
    let mut current = agent(&directory, "http://127.0.0.1:1/chat/completions");
    let mut output = vec![];
    chat(
        &mut current,
        &mut config(&directory),
        &mut Cursor::new("/resume\n/cancel\n/exit\n"),
        &mut output,
        &mut vec![],
        Vec::new(),
    )
    .unwrap();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Resume · current folder")
    );
    assert_eq!(current.archive().messages.lock().unwrap().len(), 1);
}

#[test]
fn plain_resume_does_not_list_an_unsent_current_conversation() {
    let directory = Directory::new();
    let mut current = agent(&directory, "http://127.0.0.1:1/chat/completions");
    let id = current.sessions().unwrap().id();
    let mut output = vec![];
    resume(
        &mut current,
        &config(&directory),
        None,
        &mut Cursor::new("/cancel\n"),
        &mut output,
        &mut vec![],
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(!output.contains(&id));
    assert!(output.contains("No saved conversations"));
    assert_eq!(current.sessions().unwrap().id(), id);
    assert!(
        current
            .sessions()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .is_empty()
    );
}

#[test]
fn plain_resume_can_delete_then_refresh_and_resume_another_session() {
    let directory = Directory::new();
    let endpoint = "http://127.0.0.1:1/chat/completions";
    let mut first = agent(&directory, endpoint);
    first.prepare_turn("Delete this conversation").unwrap();
    let first_id = first.sessions().unwrap().id();
    drop(first);
    let mut second = agent(&directory, endpoint);
    second.prepare_turn("Resume this conversation").unwrap();
    let second_id = second.sessions().unwrap().id();
    drop(second);
    let mut current = agent(&directory, endpoint);
    let mut output = vec![];
    let store = current.sessions().unwrap().store();
    let label = crate::sessions::label(&store.code_for(&first_id));
    let second_code = store.code_for(&second_id);
    let choices = format!("d {first_id}\ndelete\n{second_code}\n");
    resume(
        &mut current,
        &config(&directory),
        None,
        &mut Cursor::new(choices),
        &mut output,
        &mut vec![],
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert_eq!(output.matches("Resume · current folder").count(), 2);
    assert!(output.contains(&format!("Deleted {label}")));
    assert!(output.contains("Resume this conversation"));
    assert_eq!(current.sessions().unwrap().id(), second_id);
    assert!(
        current
            .sessions()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .iter()
            .all(|entry| entry.id != first_id)
    );
}

#[test]
fn cancelled_plain_delete_keeps_session_available_in_the_same_list() {
    let directory = Directory::new();
    let endpoint = "http://127.0.0.1:1/chat/completions";
    let mut saved = agent(&directory, endpoint);
    saved.prepare_turn("Keep this conversation").unwrap();
    let id = saved.sessions().unwrap().id();
    drop(saved);
    let mut current = agent(&directory, endpoint);
    let mut output = vec![];
    let choices = format!("d {id}\n\n{id}\n");
    resume(
        &mut current,
        &config(&directory),
        None,
        &mut Cursor::new(choices),
        &mut output,
        &mut vec![],
    )
    .unwrap();
    assert_eq!(current.sessions().unwrap().id(), id);
    let output = String::from_utf8(output).unwrap();
    assert_eq!(output.matches("Resume · current folder").count(), 2);
    assert!(!output.contains("Deleted #"));
}

#[test]
fn plain_resume_supports_repeated_deletions_before_returning_to_chat() {
    let directory = Directory::new();
    let endpoint = "http://127.0.0.1:1/chat/completions";
    let mut first = agent(&directory, endpoint);
    first.prepare_turn("First saved conversation").unwrap();
    let first_id = first.sessions().unwrap().id();
    drop(first);
    let mut second = agent(&directory, endpoint);
    second.prepare_turn("Second saved conversation").unwrap();
    let second_id = second.sessions().unwrap().id();
    drop(second);
    let mut current = agent(&directory, endpoint);
    let current_id = current.sessions().unwrap().id();
    let choices = format!("d {first_id}\ndelete\nd {second_id}\ndelete\n/cancel\n");
    let mut output = vec![];
    resume(
        &mut current,
        &config(&directory),
        None,
        &mut Cursor::new(choices),
        &mut output,
        &mut vec![],
    )
    .unwrap();
    assert_eq!(current.sessions().unwrap().id(), current_id);
    assert!(
        current
            .sessions()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .is_empty()
    );
    assert_eq!(
        String::from_utf8(output)
            .unwrap()
            .matches("Resume · current folder")
            .count(),
        3
    );
}

#[test]
fn plain_resume_deletes_saved_current_by_number_keeps_the_list_and_preserves_unsent_input() {
    let directory = Directory::new();
    let mut current = agent(&directory, "http://127.0.0.1:1/chat/completions");
    current
        .archive()
        .messages
        .lock()
        .unwrap()
        .push(crate::json::Value::object([
            ("role", crate::json::Value::string("user")),
            ("content", crate::json::Value::string("Sent request")),
        ]));
    current.save_session().unwrap();
    let old = current.sessions().unwrap();
    let id = old.id();
    old.input(Input {
        draft: Draft {
            text: "unsent draft".into(),
            cursor: 3,
            ..Default::default()
        },
        queued: vec!["queued request".into()],
        ..Input::default()
    });
    let mut output = vec![];
    resume(
        &mut current,
        &config(&directory),
        None,
        &mut Cursor::new("d 1\ndelete\n"),
        &mut output,
        &mut vec![],
    )
    .unwrap();
    assert_ne!(current.sessions().unwrap().id(), id);
    assert_eq!(
        current.sessions().unwrap().snapshot().input.draft.text,
        "unsent draft"
    );
    assert_eq!(
        current.sessions().unwrap().snapshot().input.queued,
        vec!["queued request".to_string()]
    );
    current.save_session().unwrap();
    old.flush().unwrap();
    assert!(
        current
            .sessions()
            .unwrap()
            .store()
            .list()
            .unwrap()
            .sessions
            .is_empty()
    );
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("new conversation opened"));
    assert!(output.contains("No saved conversations"));
    assert_eq!(output.matches("Resume · current folder").count(), 2);
}

#[test]
fn startup_reports_several_unsupported_sessions_in_one_line() {
    let directory = Directory::new();
    let agent = agent(&directory, "http://127.0.0.1:9");
    let bucket = agent.sessions().unwrap().store().bucket().to_path_buf();
    std::fs::create_dir_all(&bucket).unwrap();
    let hinted = |agent: &Agent| {
        let mut output = Vec::new();
        super::persistence::hint(agent, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    };
    // Files of the earlier flat layout.
    std::fs::write(bucket.join("1-1-1.json"), "{}").unwrap();
    assert_eq!(
        hinted(&agent),
        format!("Session 1-1-1: {}\n", crate::sessions::LEGACY)
    );
    std::fs::write(bucket.join("2-2-2.jsonl"), "{}").unwrap();
    assert_eq!(
        hinted(&agent),
        "2 saved sessions use the storage layout of an earlier Jecode version; files left unchanged\n"
    );
    // Journals of the current layout in an unsupported format.
    let future = "{\"format\":\"jecode.session.journal\",\"format_version\":99}\n";
    for id in ["3-3-3", "4-4-4"] {
        std::fs::create_dir_all(bucket.join(id)).unwrap();
        std::fs::write(bucket.join(id).join("session.jsonl"), future).unwrap();
    }
    assert_eq!(
        hinted(&agent),
        "2 saved sessions use an unsupported format or version; files left unchanged\n\
         2 saved sessions use the storage layout of an earlier Jecode version; files left unchanged\n"
    );
    assert_eq!(
        std::fs::read_to_string(bucket.join("1-1-1.json")).unwrap(),
        "{}"
    );
    assert_eq!(
        std::fs::read_to_string(bucket.join("3-3-3").join("session.jsonl")).unwrap(),
        future
    );
}

#[test]
fn a_plain_short_code_resumes_the_same_session_without_requesting_a_title() {
    let project = Directory::new();
    let server = HttpFixture::new(vec![(200, completion("Ready", vec![]))]);
    let mut old = agent(&project, &server.endpoint);
    old.run_turn("Inspect the files", &mut |_| Ok(())).unwrap();
    let handle = old.sessions().unwrap();
    let id = handle.id();
    let code = handle.store().code_for(&id);
    drop(handle);
    drop(old);
    let mut current = agent(&project, &server.endpoint);
    let mut output = Vec::new();
    resume(
        &mut current,
        &config(&project),
        Some(&code.to_ascii_lowercase()),
        &mut Cursor::new(""),
        &mut output,
        &mut Vec::new(),
    )
    .unwrap();
    assert_eq!(current.sessions().unwrap().id(), id);
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Inspect the files")
    );
    assert_eq!(server.finish().len(), 1);
}
