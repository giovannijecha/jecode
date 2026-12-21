//! The launching runtime can end while the adapter still observes the
//! application. Losing the status pipe must not end the guardian, or its
//! kill-on-close job would take the application down with it.
use super::*;
use crate::redact::Redactor;
use std::process::Stdio;

const OWNER: &str = "tools::launch::tests::owner_exit::owner_fixture";
const OWNER_WORKSPACE: &str = "JECODE_LAUNCH_OWNER_WORKSPACE";
const OBSERVATION: Duration = Duration::from_secs(10);

/// Runs only as the child of the test below, which kills it mid-observation.
#[test]
fn owner_fixture() {
    let Some(workspace) = std::env::var_os(OWNER_WORKSPACE) else {
        return;
    };
    let fixture = std::env::var_os("JECODE_LAUNCH_FIXTURE").unwrap();
    let tools = tools_at(Path::new(&workspace));
    let wait = Value::number(OBSERVATION.as_millis());
    exec(
        &tools,
        Some(Level::Full),
        &arguments(Path::new(&fixture), &[("wait_ms", wait)]),
        &Cancellation::default(),
    );
}

#[test]
#[ignore = "requires a host permitting independent process creation"]
fn a_launch_outlives_an_owner_that_exits_during_observation() {
    let workspace = Directory::new();
    let fixture = Directory::new();
    let mut owner = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", OWNER, "--nocapture"])
        .env(OWNER_WORKSPACE, workspace.path())
        .env("JECODE_LAUNCH_FIXTURE", fixture.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    wait_for_beats(fixture.path());
    owner.kill().unwrap();
    owner.wait().unwrap();
    // The adapter reports to the closed pipe once its observation ends.
    std::thread::sleep((OBSERVATION + Duration::from_secs(1)).saturating_sub(started.elapsed()));
    assert!(
        wait_for_new_heartbeat(fixture.path()),
        "the application ended with its owner's status pipe"
    );
    let tools = session_tools(&workspace);
    let observer = tools.observe_processes(Redactor::empty());
    let processes = observer.processes().unwrap();
    assert_eq!(processes.len(), 1, "the guardian no longer owns the launch");
    observer.request_stop(&processes[0].id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !observer.processes().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the launch did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!beating(fixture.path()));
}
