use super::*;

#[test]
#[ignore = "requires the system script tool for a native Unix PTY"]
fn stop_and_resume_on_input() {
    let mut t = Pty::new("direct-input");
    t.wait("Write a message");
    command(&mut t, "start terminal");
    t.wait("Native terminal started.");
    command(&mut t, "/process");
    t.wait("1 running");
    t.send(b"\r");
    t.wait("NATIVE_PASSWORD_READY");
    t.send(b"\t");
    t.wait_screen("Tab output", "NATIVE_PASSWORD_READY");
    t.send(b"\t");
    t.wait_screen("NATIVE_PASSWORD_READY", "Tab output");
    t.send(b"\x04");
    t.wait("Enter stop");
    t.resize(44, 12);
    t.send(b"\x1b");
    t.wait_screen("NATIVE_PASSWORD_READY", "Enter stop");
    t.resize(80, 24);
    t.send(b"\x04\r");
    t.wait("0 running · 1 recent");
    t.send(b"\x1b");
    t.wait_screen("Enter output", "NATIVE_PASSWORD_READY");
    t.send(b"\x1b");
    t.wait_screen("Write a message", "Find a process");
    // An explicit stop waits for a new prompt rather than waking the model.
    t.ensure_no_text("Native terminal finished.", 0);
    command(&mut t, "check the stopped process");
    t.wait("Native terminal finished.");
    t.send(b"kept draft");
    t.wait("kept draft");
    t.quit_with(b"\x11", "NATIVE_DIRECT_INPUT_RESTORED");
}

/// The fullscreen panel only observes output and controls stopping. Drive the
/// hidden prompt through the local process observer, never through chat.
pub(super) fn recover(path: &Path) {
    let script = "stty -echo; printf 'NATIVE_''PASSWORD_READY\\n'; IFS= read -r line; \
                  case \"$line\" in *🙂) ;; *) exit 9 ;; esac; \
                  printf 'NATIVE_''SECOND_READY\\n'; IFS= read -r line; \
                  test \"$line\" = finish || exit 10; printf 'NATIVE_''PTY_END\\n'";
    let exec = tool_call(
        "native-pty",
        "exec",
        Value::object([
            ("executable", Value::string("/bin/sh")),
            (
                "args",
                Value::Array(vec![Value::string("-c"), Value::string(script)]),
            ),
            ("tty", Value::Bool(true)),
            ("wait_ms", Value::number(0)),
        ]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![exec])),
        (200, completion("Native terminal started.", vec![])),
        (200, completion("Native terminal finished.", vec![])),
    ]);
    let tools = Tools::new(path).unwrap();
    let observer = tools.observe_processes(crate::redact::Redactor::empty());
    let directory = path.to_path_buf();
    let input = thread::spawn(move || {
        for (gate, text) in [
            ("password-ready", "NATIVE_SECRET_42🙂\r"),
            ("finish-ready", "finish\r"),
        ] {
            let start = Instant::now();
            while !directory.join(gate).exists() {
                assert!(start.elapsed() < Duration::from_secs(10), "missing {gate}");
                pause(10);
            }
            let processes = observer.processes().unwrap();
            assert_eq!(processes.len(), 1);
            observer
                .write_direct(&processes[0].id, text.as_bytes())
                .unwrap();
        }
    });
    launch(path, &fixture, tools);
    input.join().unwrap();
    let store = crate::sessions::Store::new(path.join("home"), path).unwrap();
    let sessions = store.list().unwrap().sessions;
    assert_eq!(sessions.len(), 1);
    let saved = store.fixture_load(&sessions[0].id).unwrap();
    assert_eq!(saved.input.draft.text, "kept draft");
    assert!(
        !format!("{:?}{:?}{:?}", saved.input, saved.messages, saved.events)
            .contains("NATIVE_SECRET_42")
    );
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| !format!("{:?}", r.body).contains("NATIVE_SECRET_42"))
    );
}

#[test]
#[ignore = "requires the system script tool for a native Unix PTY"]
fn direct_input_and_automatic_recovery() {
    let mut t = Pty::new("process-recovery");
    t.wait("Write a message");
    command(&mut t, "start terminal");
    t.wait("Native terminal started.");
    t.send(b"kept draft\x07");
    t.wait("Commands");
    t.send(b"process");
    t.wait("/process");
    t.send(b"\r");
    t.wait("1 running");
    t.send(b"\r");
    t.wait("NATIVE_PASSWORD_READY");
    std::fs::write(t.directory().join("password-ready"), "").unwrap();
    t.wait("NATIVE_SECOND_READY");
    t.send(b"\x1b");
    t.wait_screen("Enter output", "NATIVE_SECOND_READY");
    t.send(b"\r");
    t.wait_screen("NATIVE_SECOND_READY", "Enter output");
    let finish = t.mark();
    std::fs::write(t.directory().join("finish-ready"), "").unwrap();
    t.wait_after("NATIVE_PTY_END", finish);
    t.wait_for_terminal_exit(finish);
    t.send(b"\x1b");
    t.wait_screen("Enter output", "NATIVE_PTY_END");
    t.send(b"\x1b");
    t.wait_screen("/process", "Find a process");
    t.send(b"\x1b");
    t.wait_screen("kept draft", "Commands");
    t.wait_after("Native terminal finished.", finish);
    t.quit_with(b"\x11", "NATIVE_RECOVERY_RESTORED");
    t.ensure_no_text("NATIVE_SECRET_42", 0);
}
