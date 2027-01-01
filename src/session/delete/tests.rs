use super::*;
use crate::agent::Agent;
use crate::{
    backend::openrouter::OpenRouter, config::Settings, json::Value, test_support::Directory,
    tools::Tools,
};

#[test]
fn deletion_message_displays_retained_collaborator_location() {
    let report = DeleteReport {
        files: 1,
        directories: 0,
        retained_collaboration: Some(std::path::PathBuf::from("retained/child")),
        kept: Vec::new(),
    };
    let text = message("Old conversation", &report, false);
    assert!(text.ends_with("Collaborator files retained at retained/child"));
}

#[test]
fn deletion_message_names_unrecognized_entries_left_in_the_session_folder() {
    let folder = std::path::PathBuf::from("sessions")
        .join("bucket")
        .join("1-2-3");
    let report = DeleteReport {
        files: 2,
        directories: 1,
        retained_collaboration: None,
        kept: vec![folder.join("notes"), folder.join("scratch.txt")],
    };
    let text = message("Old conversation", &report, false);
    assert!(text.ends_with(&format!(
        "; Unrecognized entries kept in {}: notes, scratch.txt",
        folder.display()
    )));
}

fn fixture() -> (Directory, Agent) {
    let directory = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent
        .enable_sessions(&directory.path().join("home"))
        .unwrap();
    (directory, agent)
}

#[test]
fn deleting_current_resets_context_without_saving_an_empty_replacement() {
    let (_directory, mut agent) = fixture();
    for (role, content) in [("user", "Sent request"), ("assistant", "Saved response")] {
        agent
            .archive()
            .messages
            .lock()
            .unwrap()
            .push(Value::object([
                ("role", Value::string(role)),
                ("content", Value::string(content)),
            ]));
    }
    agent.save_session().unwrap();
    let old = agent.sessions().unwrap();
    let id = old.id();
    let (sessions, _) = sessions(agent.sessions()).unwrap();
    let current = sessions.iter().find(|entry| entry.id == id).unwrap();
    let settings = Settings::new("isolated-key".into(), "fixture/default".into()).unwrap();
    let (report, was_current) = agent
        .delete_session_selection(
            &current.id,
            &settings.backend_id,
            settings.model,
            settings.effort,
        )
        .unwrap();
    assert!(was_current);
    assert!(message(&current.label(), &report, was_current).contains("new conversation opened"));
    assert_ne!(agent.sessions().unwrap().id(), id);
    assert_eq!(agent.archive().messages.lock().unwrap().len(), 1);
    agent.save_session().unwrap();
    old.flush().unwrap();
    assert!(
        agent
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
fn unsent_current_is_absent_from_the_list() {
    let (_directory, agent) = fixture();
    let (entries, warnings) = sessions(agent.sessions()).unwrap();
    assert!(warnings.is_empty());
    assert!(entries.is_empty());
}
