//! Keyboard paths through the real Windows console, launch loop and renderer.
use super::*;
use crate::goal::Status;
use std::path::Path;

#[test]
#[ignore = "requires Windows ConPTY and PowerShell for the native Goal flow"]
fn native_windows_goal_flow() {
    let directory = Directory::new();
    let executable = std::env::current_exe().unwrap();
    let source = format!(
        "{}\n{}",
        native_pty_source(),
        include_str!("native_goal.cs")
    );
    let result = native_script::pty(
        source,
        "GoalFlow",
        &[
            &executable.to_string_lossy(),
            &directory.path().to_string_lossy(),
            "goal-flow",
        ],
        &directory,
        Duration::from_secs(60),
        false,
    );
    assert_eq!(
        result.exit_code,
        Some(0),
        "{}\n{}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(!result.timed_out);
}

pub(super) fn console(path: &Path) {
    let home = path.join("home");
    let config = SessionConfig {
        store: Store::new(home.clone()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    config.store.save(&config.settings).unwrap();
    let fixture = HttpFixture::new(vec![]);
    let agent = || {
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(path).unwrap(),
        )
    };
    let mut saved = agent();
    saved.enable_sessions(&home).unwrap();
    saved
        .goals()
        .create("Verify export using Windows fixtures")
        .unwrap();
    let id = saved.sessions().unwrap().id();
    drop(saved);
    // Reopening, without the explicit launch opt-in, leaves the Goal paused.
    crate::tui::launch(
        agent(),
        config,
        Some(Some(id.clone())),
        Default::default(),
        None,
        Default::default(),
        false,
    )
    .unwrap();
    let session = crate::sessions::Store::new(home, path)
        .unwrap()
        .fixture_load(&id)
        .unwrap();
    let goal = session.goal.unwrap();
    assert_eq!(goal.status, Status::Paused);
    assert_eq!(goal.objective, "Verify export using Linux fixtures");
    assert!(session.input.draft.text.is_empty());
    assert!(
        fixture.finish().is_empty(),
        "read and paused replacement are local"
    );
}
