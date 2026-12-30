mod driver;
mod scenarios;
use super::*;
use crate::{
    agent::Agent,
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    json::Value,
    session::SessionConfig,
    test_support::{HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{io::Write, time::Instant};

fn assert_mode_restored(tty: &File, saved: &str) {
    let restored = mode::stty(tty, &["-g"]).unwrap();
    assert!(
        restored == saved,
        "terminal mode changed: restored {restored:?}, saved {saved:?}"
    );
}

#[test]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_stopped_guardian_restores_one_title() {
    let mut terminal = driver::Pty::new("guardian-stopped");
    terminal.finish("PTY_STOPPED_GUARDIAN_RECOVERED");
}

#[test]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_wt_session_leaves_title_alone() {
    let mut terminal = driver::Pty::new("wt-session");
    terminal.finish("PTY_WT_SESSION_TITLE_UNTOUCHED");
}

#[test]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_tui_controls_and_terminal_lifetime() {
    let mut terminal = driver::Pty::new("interactive");
    terminal.wait("Write a message");
    terminal.send(b"\x07");
    terminal.wait("/mode");
    terminal.send(b"\x03/mode\r");
    terminal.wait("Mode · this conversation");
    terminal.wait("Read project files and consult the web");
    terminal.send(b"\x03");
    terminal.wait_screen("Write a message", "Mode · this conversation");
    // The guardian reports each size; a report that never arrives leaves no repaint.
    // The opening keeps blinking, so only a clearing repaint proves one arrived.
    for (columns, rows) in [(40, 12), (5, 2), (80, 24)] {
        let before = terminal.raw().len();
        terminal.resize(columns, rows);
        terminal.wait_raw(b"\x1b[2J", before);
    }
    terminal.send("\x1b[200~first α🙂\nline\x1b[201~".as_bytes());
    thread::sleep(Duration::from_millis(200));
    assert!(!terminal.directory().join("command-started").exists());
    terminal.send(b"\r");
    terminal.wait_file("command-started");
    terminal.send(b"queued follow-up\r\x1b[A edited\rkept draft\x03");
    terminal.wait("Stopped");
    terminal.send(b"\x03!");
    terminal.wait("kept draft!");
    terminal.send(b"\x15second prompt\r");
    let answer = terminal.wait("Native second answer");
    terminal.wait_after("Write a message", answer);
    terminal.send(b"\x1b[<64;10;5M");
    terminal.wait("Alt+End latest");
    terminal.send(b"\x1b[5~\x1b[6~");
    terminal.send("\x1b[200~unsent β🙂\nkept\x1b[201~".as_bytes());
    terminal.send(b"\x11");
    let resume = terminal.wait("PTY_PHASE_RESUME");
    terminal.wait_after("unsent β", resume);
    terminal.send(b"\x03!");
    terminal.wait_after("kept!", resume);
    terminal.send(b"\x15\x7f\x15");
    terminal.wait_after("Write a message", resume);
    terminal.send(b"\x11");
    let manage = terminal.wait("PTY_PHASE_MANAGE");
    terminal.wait_after("Ctrl+D delete", manage);
    terminal.send(b"\x04");
    let armed = terminal.wait_after("Delete conversation and files, stop processes?", manage);
    terminal.send(b"\x03");
    terminal.wait_after("Ctrl+D delete", armed);
    terminal.send(b"\x04\r");
    terminal.wait_screen("1 conversation", "Other saved conversation");
    let deleted = terminal.mark();
    terminal.send(b"\r");
    terminal.wait_after("Native second answer", deleted);
    terminal.send(b"/resume\r");
    terminal.wait_screen("Ctrl+D delete", "Write a message");
    terminal.send(b"\x04\r");
    terminal.wait_screen("No saved conversations", "Ctrl+D delete");
    terminal.send(b"\x11");
    terminal.finish("PTY_VERIFIED");

    let mut terminal = driver::Pty::new("owner-death");
    terminal.wait("PTY_OWNER_READY");
    terminal.kill_owner();
    terminal.finish("PTY_OWNER_RESTORED");

    let mut terminal = driver::Pty::new("guardian-loss");
    terminal.finish("PTY_GUARDIAN_RECOVERED");

    native_linux_stopped_guardian_restores_one_title();
    native_linux_wt_session_leaves_title_alone();

    for case in ["setup-cancel", "setup-success", "setup-error"] {
        let mut terminal = driver::Pty::new(case);
        terminal.wait("SETUP_SIGN_IN_WAITING");
        if case == "setup-cancel" {
            terminal.send(b"\r");
        }
        terminal.wait("SETUP_NEXT_PROMPT: ");
        terminal.send(b"next\r");
        terminal.finish("SETUP_NATIVE_DONE");
    }
}

#[test]
#[ignore = "private child fixture of the native Unix PTY check"]
fn native_pty_fixture() {
    let case = std::env::var("JECODE_TUI_CASE").unwrap();
    if case.starts_with("setup-") {
        let tty = File::open("/dev/tty").unwrap();
        let original = mode::stty(&tty, &["-g"]).unwrap();
        crate::setup::native_sign_in_fixture(&case);
        assert_mode_restored(&tty, &original);
        return;
    }
    let path = std::path::PathBuf::from(std::env::var_os("JECODE_TUI_FIXTURE").unwrap());
    let output = std::process::Command::new("tty")
        .stdin(std::process::Stdio::inherit())
        .output()
        .unwrap();
    assert!(output.status.success(), "native fixture has no terminal");
    let tty = std::path::PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    eprintln!("\nPTY_META|{}|{}", std::process::id(), tty.display());
    let tty = File::open(tty).unwrap();
    let original = mode::stty(&tty, &["-g"]).unwrap();
    if case == "wt-session" {
        let (mode, _) = mode::Mode::open(tty, |_| true).unwrap();
        drop(mode);
        assert_mode_restored(&File::open("/dev/tty").unwrap(), &original);
        eprintln!("PTY_WT_SESSION_TITLE_UNTOUCHED");
        return;
    }
    if case == "guardian-stopped" {
        // An enclosing application has its own title on the stack. The
        // fallback must pop Jecode's entry without consuming that one.
        let mut output = File::options().write(true).open("/dev/tty").unwrap();
        output.write_all(b"\x1b[22;2t\x1b]2;Outer\x07").unwrap();
        let (mut mode, _) = mode::Mode::open(tty, |_| true).unwrap();
        mode.stop_for_fixture();
        drop(mode);
        output.write_all(b"\x1b[23;2t").unwrap();
        assert_mode_restored(&File::open("/dev/tty").unwrap(), &original);
        eprintln!("PTY_STOPPED_GUARDIAN_RECOVERED");
        return;
    }
    if scenarios::fixture(&case, &path, &tty, &original) {
        return;
    }
    if std::env::var("JECODE_TUI_CASE").unwrap() == "guardian-loss" {
        let mut terminal = Terminal::open().unwrap();
        terminal.mode.close_for_fixture();
        assert!(terminal.check().is_err());
        let at = Instant::now();
        drop(terminal);
        assert!(at.elapsed() < Duration::from_secs(1));
        assert_mode_restored(&tty, &original);
        // A handled startup error after the terminal opened restores it too.
        let fixture = HttpFixture::new(vec![]);
        let config = SessionConfig {
            store: Store::new(path.join("home")),
            settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
        };
        config.store.save(&config.settings).unwrap();
        let agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(&path).unwrap(),
        );
        let resumed = crate::tui::launch(
            agent,
            config,
            Some(Some("missing-conversation".into())),
            Default::default(),
            None,
            Default::default(),
        );
        assert!(resumed.is_err(), "missing conversation resumed");
        assert_mode_restored(&tty, &original);
        assert!(fixture.finish().is_empty());
        eprintln!("PTY_GUARDIAN_RECOVERED");
        return;
    }
    if std::env::var("JECODE_TUI_CASE").unwrap() == "owner-death" {
        let _mode = mode::Mode::open(tty, |_| true).unwrap();
        eprintln!("PTY_OWNER_READY");
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Running a native foreground command.",
                vec![tool_call(
                    "native-command",
                    "execute",
                    Value::object([
                        ("executable", Value::string("/bin/sh")),
                        (
                            "args",
                            Value::Array(vec![
                                Value::string("-c"),
                                Value::string(
                                    "printf started > command-started; sleep 30; printf late > late.txt",
                                ),
                            ]),
                        ),
                    ]),
                )],
            ),
        ),
        (
            200,
            completion(
                &format!(
                    "# Native second answer\n{}Native second answer\nReady after interruption.",
                    "Retained native conversation row.\n".repeat(40)
                ),
                vec![],
            ),
        ),
    ]);
    let mut settings =
        Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    // The sleep/interruption command requires Full.
    settings.default_mode = crate::mode::Mode::Full;
    let config = || SessionConfig {
        store: Store::new(path.join("home")),
        settings: settings.clone(),
    };
    config().store.save(&settings).unwrap();
    let agent = || {
        let agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(&path).unwrap(),
        );
        agent.modes().set_default(settings.default_mode);
        agent.modes().set(settings.default_mode).unwrap();
        agent
    };
    crate::tui::launch(
        agent(),
        config(),
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    assert_mode_restored(&tty, &original);
    assert!(!path.join("late.txt").exists());
    let sessions = crate::sessions::Store::new(path.join("home"), &path).unwrap();
    let listing = sessions.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    let id = &listing.sessions[0].id;
    let saved = sessions.fixture_load(id).unwrap();
    assert_eq!(saved.input.draft.text, "unsent β🙂\nkept");
    assert!(!saved.pending.active);
    let prompts: Vec<_> = saved
        .messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .map(|message| message.get("content").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(prompts, ["first α🙂\nline", "second prompt"]);
    assert_eq!(
        saved
            .input
            .history
            .iter()
            .map(|prompt| prompt.text.as_str())
            .collect::<Vec<_>>(),
        prompts
    );
    assert!(saved.input.queued.is_empty());
    assert_eq!(
        saved.input.paused.as_ref().unwrap().text,
        "queued follow-up edited"
    );
    assert!(
        saved
            .events
            .iter()
            .any(|event| event.get("type").and_then(Value::as_str) == Some("turn_error"))
    );
    eprintln!("\r\nPTY_PHASE_RESUME");
    crate::tui::launch(
        agent(),
        config(),
        Some(Some(id.clone())),
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    assert_mode_restored(&tty, &original);
    assert!(
        sessions
            .fixture_load(id)
            .unwrap()
            .input
            .draft
            .text
            .is_empty()
    );
    let mut other = agent();
    other.enable_sessions(&path.join("home")).unwrap();
    other
        .archive()
        .messages
        .lock()
        .unwrap()
        .push(Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Other saved conversation")),
        ]));
    other.save_session().unwrap();
    drop(other);
    eprintln!("\r\nPTY_PHASE_MANAGE");
    crate::tui::launch(
        agent(),
        config(),
        Some(None),
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    assert_mode_restored(&tty, &original);
    assert!(sessions.list().unwrap().sessions.is_empty());
    assert!(sessions.fixture_load(id).is_err());
    assert_eq!(fixture.finish().len(), 2);
    eprintln!("PTY_VERIFIED");
}

mod npm_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    #[ignore = "requires a native PTY and a staged npm package"]
    fn npm_launcher_native_tui() {
        let node = PathBuf::from(
            std::env::var_os("JECODE_NPM_NODE")
                .expect("set JECODE_NPM_NODE to the absolute node path"),
        );
        let launcher = PathBuf::from(
            std::env::var_os("JECODE_NPM_LAUNCHER")
                .expect("set JECODE_NPM_LAUNCHER to the packed bin/jecode.cjs"),
        );
        assert!(node.is_absolute() && node.is_file());
        assert!(launcher.is_absolute() && launcher.is_file());
        let mut terminal = driver::Pty::new_external(&node, &launcher);
        terminal.wait("Write a message");
        terminal.send(b"router");
        terminal.wait("router");
        for (columns, rows) in [(44, 12), (80, 24)] {
            let at = terminal.mark();
            terminal.resize(columns, rows);
            terminal.wait_after("router", at);
        }
        let cleared = terminal.mark();
        terminal.send(b"\x15");
        terminal.wait_after("Write a message", cleared);
        let at = terminal.raw().len();
        terminal.send(b"\x11");
        terminal.wait_raw(b"\x1b[?1049l", at);
        terminal.finish("");
        terminal.ensure_no_text("jecode resume ", 0);
    }
}
