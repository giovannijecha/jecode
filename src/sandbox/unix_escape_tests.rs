//! Routes around the Workspace policy on Linux, each through the tool
//! path a model uses. Terminal access is covered by `native_unix_*` in the TUI tests,
//! which run under a real controlling terminal.

use super::unix_tests::{assert_exit, available, exec, fixture, run, text};
use super::*;
use crate::test_support::Directory;

/// The dynamic loader acts before `main`, so these would run code in the guardian
/// outside the policy. Its trace names each program it starts, and the guardian must
/// not be one of them; the command still gets the value it asked for.
#[test]
fn loader_variables_reach_the_command_but_never_the_guardian() {
    if !available() {
        return;
    }
    let root = Directory::new();
    let tools = fixture(root.path());
    let trace = root.path().join("trace");
    let result = run(
        &tools,
        "exec",
        Value::object([
            ("executable", Value::string("/bin/sh")),
            (
                "args",
                Value::Array(vec![
                    Value::string("-c"),
                    Value::string("printf '[%s]' \"$LD_DEBUG_OUTPUT\""),
                ]),
            ),
            (
                "env",
                Value::object([
                    ("LD_DEBUG", Value::string("files")),
                    ("LD_DEBUG_OUTPUT", Value::string(trace.to_string_lossy())),
                ]),
            ),
            ("timeout_seconds", Value::number(30)),
        ]),
    );
    assert_exit(&result, 0);
    assert!(
        !text(&result, "stderr").contains("process_unix"),
        "{result:?}"
    );
    assert_eq!(
        text(&result, "stdout"),
        format!("[{}]", trace.display()),
        "{result:?}"
    );
    for entry in std::fs::read_dir(root.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().contains("trace.") {
            let contents = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(!contents.contains("process_unix"), "{contents}");
        }
    }
}

/// A Workspace command must keep working when the home folder does not exist.
#[test]
fn commands_run_without_a_home_folder() {
    const MISSING: &str = "/nonexistent/jecode-home";
    if !available() {
        return;
    }
    if std::env::var_os("HOME").is_none_or(|home| home != MISSING) {
        let name = "sandbox::unix_escape_tests::commands_run_without_a_home_folder";
        let status = Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture"])
            .env("HOME", MISSING)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = Directory::new();
    let tools = fixture(root.path());
    assert_exit(&exec(&tools, "/bin/sh", &["-c", "exit 0"]), 0);
}
