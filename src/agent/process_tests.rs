use super::*;
use crate::test_support::{Directory, HttpFixture, completion, tool_call};
use std::time::{Duration, Instant};

const HEARTBEAT: &[&str] = &["heartbeat", "out:ready\n"];

fn agent(home: &Directory, directory: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn heartbeat(directory: &Directory) -> u64 {
    std::fs::metadata(directory.path().join("heartbeat")).map_or(0, |metadata| metadata.len())
}

fn alive(directory: &Directory) -> bool {
    let started = Instant::now();
    let before = heartbeat(directory);
    while started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
        if heartbeat(directory) > before {
            return true;
        }
    }
    false
}

fn stopped(directory: &Directory) -> bool {
    let before = heartbeat(directory);
    std::thread::sleep(Duration::from_millis(400));
    heartbeat(directory) == before
}

fn poll(agent: &Agent, id: &str) -> Value {
    agent.tools.execute(
        "process",
        &Value::object([
            ("action", Value::string("poll")),
            ("process_id", Value::string(id)),
        ])
        .encode(),
    )
}

fn heartbeat_args() -> Value {
    let mut args = crate::test_support::execute_args(HEARTBEAT);
    if let Value::Object(fields) = &mut args {
        fields.insert("wait_ms".into(), Value::number(0));
    }
    args
}

fn start(agent: &Agent) -> String {
    let result = agent.tools.execute("execute", &heartbeat_args().encode());
    result
        .get("process_id")
        .and_then(Value::as_str)
        .unwrap()
        .into()
}

fn launch_result(agent: &Agent) -> Value {
    agent
        .messages
        .lock()
        .unwrap()
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some("start"))
        .and_then(|message| message.get("content").and_then(Value::as_str))
        .map(|content| crate::json::parse(content).unwrap())
        .unwrap()
}

#[test]
fn background_shell_processes_span_turns_and_end_only_with_their_conversation() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Starting",
                vec![tool_call("start", "execute", heartbeat_args())],
            ),
        ),
        (200, completion("Started", vec![])),
        (
            200,
            completion(
                "Checking",
                vec![tool_call(
                    "check",
                    "process",
                    Value::object([("action", Value::string("list"))]),
                )],
            ),
        ),
        (200, completion("Still running", vec![])),
    ]);
    let mut agent = agent(&home, &directory, &fixture.endpoint);
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    agent
        .run_turn("Start the watcher", &mut |event| match event {
            Event::Recovering { error, .. } => Err(format!("Unexpected fixture recovery: {error}")),
            _ => Ok(()),
        })
        .unwrap();
    let result = launch_result(&agent);
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some("running")
    );
    let id = result
        .get("process_id")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    assert!(alive(&directory));

    // Interrupting a turn does not own the process; a later turn still sees it.
    agent.cancellation().cancel();
    agent.cancellation().reset();
    agent
        .run_turn("Check the watcher", &mut |event| match event {
            Event::Recovering { error, .. } => Err(format!("Unexpected fixture recovery: {error}")),
            _ => Ok(()),
        })
        .unwrap();
    let listed = agent.messages.lock().unwrap().iter().any(|message| {
        message.get("tool_call_id").and_then(Value::as_str) == Some("check")
            && message
                .get("content")
                .and_then(Value::as_str)
                .is_some_and(|content| content.contains(&id) && content.contains("running"))
    });
    assert!(listed);
    assert!(alive(&directory));

    // A failed switch keeps the current conversation's processes.
    assert!(agent.resume("1-2-3").is_err());
    assert!(alive(&directory));
    let original = agent.sessions().unwrap().id();

    agent
        .start_new(agent.model().into(), agent.effort())
        .unwrap();
    assert!(stopped(&directory));
    assert!(poll(&agent, &id).get("error").is_some());

    // A resumed conversation shows historical IDs without restarting anything.
    let second = start(&agent);
    assert!(alive(&directory));
    agent.resume(&original).unwrap();
    assert!(stopped(&directory));
    for id in [&id, &second] {
        let stale = poll(&agent, id);
        assert!(
            stale
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|error| error.contains("never restarted")),
            "{stale:?}"
        );
    }
    assert!(stopped(&directory));
    assert_eq!(fixture.finish().len(), 4);
}

const APP_ARGS: [&str; 3] = [
    "--exact",
    "agent::process_tests::application_fixture",
    "--nocapture",
];
const APP_ROLE: &str = "JECODE_TEST_EXEC_TREE";

#[test]
fn application_fixture() {
    use std::io::Write;
    let Ok(role) = std::env::var(APP_ROLE) else {
        return;
    };
    assert!(matches!(role.as_str(), "app" | "child"));
    // Each process holds its own lock until exit and records every start.
    let mut lifetime = std::fs::File::options()
        .create(true)
        .read(true)
        .append(true)
        .open(&role)
        .unwrap();
    lifetime.try_lock().unwrap();
    lifetime.write_all(b"x").unwrap();
    if role == "app" {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(APP_ARGS)
            .env(APP_ROLE, "child")
            .status()
            .unwrap();
        assert!(status.success());
    } else {
        println!("application worker ready");
        // Bound both processes even if supervision fails.
        std::thread::sleep(Duration::from_secs(30));
    }
}

#[test]
fn background_exec_tree_survives_turns_and_mode_changes_but_not_runtime_drop() {
    use crate::mode::Mode;
    let home = Directory::new();
    let directory = Directory::new();
    let launch = Value::object([
        (
            "executable",
            Value::string(std::env::current_exe().unwrap().to_string_lossy()),
        ),
        ("args", Value::Array(APP_ARGS.map(Value::string).into())),
        ("env", Value::object([(APP_ROLE, Value::string("app"))])),
        ("wait_ms", Value::number(0)),
    ]);
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion("", vec![tool_call("start", "execute", launch)]),
        ),
        (200, completion("Started", vec![])),
        (200, completion("No changes", vec![])),
    ]);
    let mut running = agent(&home, &directory, &fixture.endpoint);
    running.modes().set(Mode::Full).unwrap();
    running.run_turn("Start the app", &mut |_| Ok(())).unwrap();
    let result = launch_result(&running);
    assert_eq!(
        result.get("status"),
        Some(&Value::string("running")),
        "{result:?}"
    );
    let id = result.get("process_id").and_then(Value::as_str).unwrap();
    let mut stdout = result
        .get("stdout")
        .and_then(|s| s.get("head"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    let started = Instant::now();
    while !stdout.contains("application worker ready") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "worker not ready: {stdout}"
        );
        std::thread::sleep(Duration::from_millis(20));
        let page = poll(&running, id);
        assert_eq!(
            page.get("status"),
            Some(&Value::string("running")),
            "{page:?}"
        );
        stdout.push_str(
            page.get("stdout")
                .and_then(|s| s.get("head"))
                .and_then(Value::as_str)
                .unwrap(),
        );
    }

    let held = |role: &str| {
        let file = std::fs::File::open(directory.path().join(role)).unwrap();
        match file.try_lock() {
            Ok(()) => false,
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(error) => panic!("checking {role}: {error}"),
        }
    };
    running.modes().set(Mode::Inspect).unwrap();
    running.run_turn("Review the app", &mut |_| Ok(())).unwrap();
    assert!(held("app") && held("child"));
    running.modes().set(Mode::Full).unwrap();
    assert_eq!(
        poll(&running, id).get("status"),
        Some(&Value::string("running"))
    );
    assert!(held("app") && held("child"));
    running.save_session().unwrap();
    let session = running.sessions().unwrap().id();
    drop(running);
    assert!(!held("app") && !held("child"));

    let mut resumed = agent(&home, &directory, &fixture.endpoint);
    resumed.resume(&session).unwrap();
    assert!(resumed.processes().processes().unwrap().is_empty());
    assert!(poll(&resumed, id).get("error").is_some());
    let output = resumed.tools.execute(
        "read",
        &Value::object([(
            "path",
            result
                .get("stdout")
                .unwrap()
                .get("reference")
                .unwrap()
                .clone(),
        )])
        .encode(),
    );
    assert!(
        output
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("application worker ready")),
        "{output:?}"
    );
    for role in ["app", "child"] {
        assert_eq!(
            std::fs::read(directory.path().join(role)).unwrap(),
            b"x",
            "{role} restarted"
        );
    }
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn deleting_the_live_session_stops_its_processes() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut agent = agent(&home, &directory, &fixture.endpoint);
    let id = start(&agent);
    assert!(alive(&directory));
    let current = agent.sessions().unwrap().id();
    let (_, replaced) = agent
        .delete_session(&current, agent.model().into(), agent.effort())
        .unwrap();
    assert!(replaced);
    assert!(stopped(&directory));
    assert!(poll(&agent, &id).get("error").is_some());
}

#[test]
fn failed_live_session_deletion_preserves_its_processes() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut agent = agent(&home, &directory, &fixture.endpoint);
    let process_id = start(&agent);
    assert!(alive(&directory));
    let session = agent.sessions().unwrap();
    let session_id = session.id();
    // A directory where a session sidecar belongs blocks deletion.
    let folder = session.store().session_directory(&session_id);
    std::fs::create_dir_all(&folder).unwrap();
    let blocker = folder.join("summary.tmp-1-2-3");
    std::fs::create_dir(&blocker).unwrap();

    let error = agent
        .delete_session(&session_id, agent.model().into(), agent.effort())
        .unwrap_err();
    assert!(error.contains("special entry"), "{error}");
    assert_eq!(agent.sessions().unwrap().id(), session_id);
    assert_eq!(
        poll(&agent, &process_id)
            .get("status")
            .and_then(Value::as_str),
        Some("running")
    );
    assert!(alive(&directory));

    std::fs::remove_dir(blocker).unwrap();
}
