//! Native ConPTY exercise of the Rust terminal panel and direct PTY routing.
use super::*;

#[test]
#[ignore = "requires Windows ConPTY and PowerShell for native direct input"]
fn native_windows_direct_input() {
    run("direct-input");
    run("stop-terminal");
}

fn run(scenario: &str) {
    let directory = Directory::new();
    let executable = std::env::current_exe().unwrap();
    let result = native_script::pty(
        native_pty_source(),
        "Run",
        &[
            &executable.to_string_lossy(),
            &directory.path().to_string_lossy(),
            scenario,
        ],
        &directory,
        Duration::from_secs(60),
        false,
    );
    assert_eq!(
        result.exit_code,
        Some(0),
        "{scenario}: {}\n{}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(!result.timed_out);
}

/// The process sheet is an output viewer. Supply private input through the
/// local observer only after the parent sees each live prompt in ConPTY.
pub(super) fn console(path: &std::path::Path) {
    use crate::json::Value;
    let script = r#"
        $first = Read-Host -Prompt ('NATIVE_' + 'PASSWORD_READY') -AsSecureString
        $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($first)
        try {
            $line = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
            if (!$line.EndsWith([char]::ConvertFromUtf32(0x1F642))) { throw 'Unicode input lost' }
        } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
        Write-Output ('NATIVE_' + 'PTY_DONE')
        $second = Read-Host -Prompt ('NATIVE_' + 'SECOND_READY') -AsSecureString
        if ($second.Length -ne 6) { throw 'Second input lost' }
        Write-Output ('NATIVE_' + 'PTY_END')
    "#;
    let args = ["-NoLogo", "-NoProfile", "-Command", script].map(Value::string);
    let exec = tool_call(
        "native-pty",
        "exec",
        Value::object([
            ("executable", Value::string("powershell.exe")),
            ("args", Value::Array(args.into())),
            ("tty", Value::Bool(true)),
            ("wait_ms", Value::number(0)),
        ]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![exec])),
        (200, completion("Native terminal started.", vec![])),
        (200, completion("Native terminal finished.", vec![])),
    ]);
    let mut settings =
        Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    settings.default_mode = crate::mode::Mode::Full;
    let config = SessionConfig {
        store: Store::new(path.join("home")),
        settings,
    };
    config.store.save(&config.settings).unwrap();
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(path).unwrap(),
    );
    let observer = agent.processes();
    let directory = path.to_owned();
    let input = thread::spawn(move || {
        for (signal, line) in [
            ("password-ready", "NATIVE_SECRET_42🙂\r"),
            ("finish-ready", "finish\r"),
        ] {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !directory.join(signal).exists() {
                assert!(Instant::now() < deadline, "missing {signal}");
                thread::sleep(Duration::from_millis(10));
            }
            let processes = observer.processes().unwrap();
            assert_eq!(processes.len(), 1);
            observer
                .write_direct(&processes[0].id, line.as_bytes())
                .unwrap();
        }
    });
    crate::tui::launch(
        agent,
        config,
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    input.join().unwrap();
    let store = crate::sessions::Store::new(path.join("home"), path).unwrap();
    let sessions = store.list().unwrap().sessions;
    assert_eq!(sessions.len(), 1);
    let saved = store.fixture_load(&sessions[0].id).unwrap();
    assert_eq!(saved.input.draft.text, "kept draft");
    let archive = format!("{:?}{:?}{:?}", saved.input, saved.messages, saved.events);
    assert!(!archive.contains("NATIVE_SECRET_42"));
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| !r.body.encode().contains("NATIVE_SECRET_42"))
    );
}
