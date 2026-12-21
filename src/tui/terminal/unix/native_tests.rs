mod driver;
mod npm_tests;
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

#[cfg(target_os = "macos")]
const PENDIN: u32 = 0x2000_0000;

#[cfg(target_os = "macos")]
fn without_pendin(snapshot: &str) -> String {
    // Darwin marks pending input for reprocessing when ICANON is restored.
    // https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/tty.c#L1358-L1391
    let mut found = false;
    let fields = snapshot
        .split(':')
        .map(|field| {
            if let Some(flags) = field.strip_prefix("lflag=") {
                found = true;
                let flags = u32::from_str_radix(flags, 16).unwrap();
                format!("lflag={:x}", flags & !PENDIN)
            } else {
                field.to_owned()
            }
        })
        .collect::<Vec<_>>();
    assert!(found, "native terminal snapshot omitted lflag: {snapshot}");
    fields.join(":")
}

fn mode_matches(restored: &str, saved: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        without_pendin(restored) == without_pendin(saved)
    }
    #[cfg(not(target_os = "macos"))]
    {
        restored == saved
    }
}

fn assert_mode_restored(tty: &File, saved: &str) {
    let restored = mode::stty(tty, &["-g"]).unwrap();
    assert!(
        mode_matches(&restored, saved),
        "terminal mode changed: restored {restored:?}, saved {saved:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_mode_comparison_preserves_all_other_settings() {
    let saved = "v2:lflag=5cb:0011aabb";
    assert!(mode_matches("v2:lflag=200005cb:0011aabb", saved));
    assert!(!mode_matches("v2:lflag=200005ca:0011aabb", saved));
    assert!(!mode_matches("v2:lflag=200005cb:0011aabc", saved));
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_tui_controls_and_terminal_lifetime() {
    controls_and_terminal_lifetime();
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires the system script tool to exercise an isolated native macOS PTY"]
fn native_macos_tui_controls_and_terminal_lifetime() {
    controls_and_terminal_lifetime();
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_stopped_guardian_restores_one_title() {
    stopped_guardian_restores_one_title();
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires the system script tool to exercise an isolated native macOS PTY"]
fn native_macos_stopped_guardian_restores_one_title() {
    stopped_guardian_restores_one_title();
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires util-linux script to exercise an isolated native Linux PTY"]
fn native_linux_wt_session_leaves_title_alone() {
    wt_session_leaves_title_alone();
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires the system script tool to exercise an isolated native macOS PTY"]
fn native_macos_wt_session_leaves_title_alone() {
    wt_session_leaves_title_alone();
}

fn stopped_guardian_restores_one_title() {
    let mut terminal = driver::Pty::new("guardian-stopped");
    terminal.finish("PTY_STOPPED_GUARDIAN_RECOVERED");
}

fn wt_session_leaves_title_alone() {
    let mut terminal = driver::Pty::new("wt-session");
    terminal.finish("PTY_WT_SESSION_TITLE_UNTOUCHED");
}

fn controls_and_terminal_lifetime() {
    let mut terminal = driver::Pty::new("interactive");
    terminal.wait("Ask anything");
    terminal.send(b"\x03/help\r");
    let help = terminal.wait("Help");
    terminal.wait_after("Commands", help);
    terminal.send(b"\x03/settings\r");
    let settings = terminal.wait("Settings · saved defaults");
    terminal.wait_after("Providers", settings);
    terminal.send(b"7");
    let providers = terminal.wait_after("Credentials", settings);
    terminal.send(b"1");
    let api_keys = terminal.wait_after("Providers › API keys", providers);
    terminal.send(b"1");
    let key = terminal.wait_after("Enter validate and save", api_keys);
    terminal.send(b"\x03");
    let api_keys = terminal.wait_after("Providers › API keys", key);
    terminal.send(b"\x03");
    let providers = terminal.wait_after("Credentials", api_keys);
    terminal.send(b"\x03");
    terminal.wait_after("Settings · saved defaults", providers);
    terminal.send(b"\x03");
    // The guardian reports each size; a report that never arrives leaves no repaint.
    // The opening keeps blinking, so only a clearing repaint proves one arrived.
    for (columns, rows) in [(40, 12), (5, 2), (80, 24)] {
        let before = terminal.mark();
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
    terminal.send(b"\x03second prompt\r");
    let answer = terminal.wait("Native second answer");
    terminal.wait_after("Done", answer);
    terminal.send(b"\x1b[<64;10;5M");
    terminal.wait("back to bottom");
    terminal.send(b"\x1b[5~\x1b[6~");
    terminal.send("\x1b[200~unsent β🙂\nkept\x1b[201~".as_bytes());
    terminal.send(b"\x11");
    let resume = terminal.wait("PTY_PHASE_RESUME");
    terminal.wait_after("unsent β", resume);
    terminal.send(b"\x03\x11");
    let manage = terminal.wait("PTY_PHASE_MANAGE");
    terminal.wait_after("Ctrl+D delete", manage);
    terminal.send(b"\x04");
    let armed = terminal.wait_after("Delete conversation and files, stop processes?", manage);
    terminal.send(b"\x03");
    let cancelled = terminal.wait_after("Ctrl+D delete", armed);
    terminal.send(b"\x04\r");
    let deleted = terminal.wait_after("Deleted Other saved conversation", cancelled);
    terminal.wait_after("Ctrl+D delete", deleted);
    terminal.send(b"\r");
    let resumed = terminal.wait_after("Native second answer", deleted);
    terminal.send(b"/resume\r\x04\r");
    let current = terminal.wait_after("Conversation deleted", resumed);
    terminal.wait_after("No saved conversations", current);
    terminal.send(b"\x11");
    terminal.finish("PTY_VERIFIED");

    let mut terminal = driver::Pty::new("owner-death");
    terminal.wait("PTY_OWNER_READY");
    terminal.kill_owner();
    terminal.finish("PTY_OWNER_RESTORED");

    let mut terminal = driver::Pty::new("guardian-loss");
    terminal.finish("PTY_GUARDIAN_RECOVERED");

    stopped_guardian_restores_one_title();
    wt_session_leaves_title_alone();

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
    #[cfg(target_os = "macos")]
    {
        // Independent control: clear any incoming PENDIN while entering raw
        // mode, then restore canonical settings without running Jecode.
        let control_saved = without_pendin(&original);
        mode::stty(&tty, &["raw", "-pendin"]).unwrap();
        let raw = mode::stty(&tty, &["-g"]).unwrap();
        assert_eq!(raw, without_pendin(&raw), "raw mode retained PENDIN");
        mode::stty(&tty, &[&control_saved]).unwrap();
        let restored = mode::stty(&tty, &["-g"]).unwrap();
        eprintln!("PTY_PENDIN_CONTROL|saved={control_saved}|raw={raw}|restored={restored}");
        assert!(mode_matches(&restored, &control_saved));
        assert_ne!(
            restored, control_saved,
            "raw-mode control did not set PENDIN"
        );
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
            false,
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
    let fixture = HttpFixture::with_wait(
        vec![
            (
                200,
                completion(
                    "Running a native foreground command.",
                    vec![tool_call(
                        "native-command",
                        "bash",
                        Value::object([(
                            "command",
                            Value::string(
                                "printf started > command-started; sleep 30; printf late > late.txt",
                            ),
                        )]),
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
        ],
        Duration::from_secs(20),
    );
    let mut settings =
        Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    // The fixture explicitly opts into Full for its private sleep/interruption
    // command, so it depends on the terminal alone and not on confinement.
    settings.default_permissions = crate::permissions::Level::Full;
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
        agent
            .permissions()
            .set_default(settings.default_permissions);
        agent
    };
    crate::tui::launch(
        agent(),
        config(),
        None,
        Default::default(),
        None,
        Default::default(),
        false,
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
        false,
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
        false,
    )
    .unwrap();
    assert_mode_restored(&tty, &original);
    assert!(sessions.list().unwrap().sessions.is_empty());
    assert!(sessions.fixture_load(id).is_err());
    assert_eq!(fixture.finish().len(), 2);
    eprintln!("PTY_VERIFIED");
}
