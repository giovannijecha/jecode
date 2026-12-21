use super::*;
use crate::{agent::Agent, backend::openrouter::OpenRouter, redact::Redactor};
#[cfg(windows)]
use std::fs;

// A launcher hands a locked temporary file to a long-running child and exits.
// The only stop target after reopening must be the guardian, never the old PID.
#[test]
#[cfg_attr(
    windows,
    ignore = "requires a host permitting independent process creation"
)]
fn deleting_reopened_session_stops_descendants_and_removes_locked_files() {
    let home = Directory::new();
    let workspace = Directory::new();
    let fixture = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(workspace.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
        .archive()
        .messages
        .lock()
        .unwrap()
        .push(Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Launch a fixture")),
        ]));
    agent.save_session().unwrap();
    let handle = agent.sessions().unwrap();
    let store = handle.store();
    let id = handle.id();
    let dir = store.session_directory(&id);
    let mut tools = Tools::new(workspace.path()).unwrap();
    tools.configure_temporary(store.temporary_area(&id).unwrap());
    let mut args = arguments(fixture.path(), &[("wait_ms", Value::number(10000))]);
    if let Value::Object(fields) = &mut args
        && let Some(Value::Object(env)) = fields.get_mut("env")
    {
        env.insert("JECODE_LAUNCH_CHILD".into(), Value::string("1"));
    }
    let result = exec(&tools, Some(Level::Full), &args, &Cancellation::default());
    assert_eq!(
        result.get("application").and_then(Value::as_str),
        Some("exited"),
        "{result:?}"
    );
    wait_for_beats(fixture.path());
    let file = dir.join("tmp/runners-start.txt");
    assert!(file.is_file());
    #[cfg(windows)]
    assert_eq!(fs::remove_file(&file).unwrap_err().raw_os_error(), Some(32));
    assert!(store.delete(&id).is_err(), "another writer holds the lease");
    drop((agent, tools, handle));
    assert!(wait_for_new_heartbeat(fixture.path()));
    let reopened = crate::sessions::Store::new(home.path().to_owned(), workspace.path()).unwrap();
    let mut resumed = Tools::new(workspace.path()).unwrap();
    resumed.configure_temporary(reopened.temporary_area(&id).unwrap());
    let observer = resumed.observe_processes(Redactor::empty());
    let processes = observer.processes().unwrap();
    assert_eq!(processes.len(), 1);
    assert_eq!(
        processes[0].id,
        result.get("process_id").unwrap().as_str().unwrap()
    );
    assert!(processes[0].command.contains("Persistent"));
    let report = reopened.delete(&id).unwrap();
    assert!(report.kept.is_empty());
    assert!(!file.exists() && !dir.join("tmp").exists());
    assert!(!dir.join("session.jsonl").exists() && !dir.join(&processes[0].id).exists());
    assert!(observer.processes().unwrap().is_empty());
    assert!(!beating(fixture.path()), "a descendant survived deletion");
}

#[test]
#[cfg_attr(
    windows,
    ignore = "requires a host permitting independent process creation"
)]
fn manual_stop_is_scoped_to_the_launching_session() {
    let workspace = Directory::new();
    let fixture = Directory::new();
    let tools = session_tools(&workspace);
    let result = exec(
        &tools,
        Some(Level::Full),
        &arguments(fixture.path(), &[]),
        &Cancellation::default(),
    );
    wait_for_beats(fixture.path());
    let id = result.get("process_id").unwrap().as_str().unwrap();
    let other = Directory::new();
    assert!(
        session_tools(&other)
            .observe_processes(Redactor::empty())
            .request_stop(id)
            .is_err()
    );
    assert!(wait_for_new_heartbeat(fixture.path()));
    let observer = tools.observe_processes(Redactor::empty());
    assert_eq!(observer.request_stop(id).unwrap().status, "stopping");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !observer.processes().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let poll = Value::object([
        ("action", Value::string("poll")),
        ("process_id", Value::string(id)),
    ])
    .encode();
    assert_eq!(
        tools
            .execute("process", &poll)
            .get("status")
            .and_then(Value::as_str),
        Some("exited")
    );
    assert!(
        session_tools(&other)
            .execute("process", &poll)
            .get("error")
            .is_some()
    );
    assert!(!beating(fixture.path()));
}
