use super::*;
use crate::tui::terminal::fixtures;
use crate::{
    agent::Agent,
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    session::SessionConfig,
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};

#[path = "activity_tests.rs"]
mod activity_tests;
#[path = "agents_tests.rs"]
mod agents_tests;
#[path = "mark_tests.rs"]
mod mark_tests;
#[path = "work_tests.rs"]
mod work_tests;

#[path = "trace_tests.rs"]
mod trace_tests;

#[path = "console_probe.rs"]
mod console_probe;
use console_probe::snapshot as probe;

#[path = "native_direct_input.rs"]
mod native_direct_input;

#[path = "native_npm.rs"]
mod native_npm;

#[path = "native_modes.rs"]
mod native_modes;

#[path = "native_background.rs"]
mod native_background;

#[path = "native_active_history.rs"]
mod native_active_history;

#[path = "native_idle.rs"]
mod native_idle;

#[path = "native_auth_panels.rs"]
mod native_auth_panels;

#[path = "native_processes.rs"]
mod native_processes;

#[path = "native_references.rs"]
mod native_references;

#[path = "native_reference_edits.rs"]
mod native_reference_edits;

#[path = "native_script.rs"]
mod native_script;

#[path = "native_titles.rs"]
mod native_titles;

#[path = "native_work_cards.rs"]
mod native_work_cards;

fn wait_for_width(terminal: &Terminal, expected: usize) {
    if terminal.size.0 == expected {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(Input::Size(size)) = terminal.input.recv_timeout(Duration::from_millis(200))
            && size.width == expected
        {
            return;
        }
    }
    panic!("ConPTY did not resize to {expected} columns");
}

fn native_pty_source() -> String {
    use crate::tui::theme;
    // What the light palette draws, as the bytes a terminal receives.
    theme::set_light(true);
    let (light_body, light_placeholder) = (format!("{}m", theme::BODY), format!("{}m", theme::DIM));
    theme::set_light(false);
    format!(
        "{}\n{}\n{}\n{}\n{}",
        include_str!("native_pty.cs"),
        include_str!("native_direct_input.cs"),
        include_str!("native_modes.cs"),
        include_str!("native_splash.cs"),
        include_str!("native_title.cs")
    )
    .replace(
        "JECODE_CUSTOM_TITLE",
        &CUSTOM_TITLE
            .encode_utf16()
            .map(|unit| format!("\\u{unit:04x}"))
            .collect::<String>(),
    )
    .replace(
        "JECODE_WARNING_FOREGROUND",
        &format!("\\x1b[{}m", crate::tui::theme::WARNING),
    )
    .replace("JECODE_LIGHT_BODY", &light_body)
    .replace("JECODE_LIGHT_PLACEHOLDER", &light_placeholder)
    .replace(
        "JECODE_COMMAND_COUNT",
        &crate::session::commands::COMMANDS.len().to_string(),
    )
}

#[test]
#[ignore = "requires Windows ConPTY for the real startup screen"]
fn native_windows_startup_minimal() {
    for scenario in ["startup-splash", "startup-fresh", "startup-setup-fresh"] {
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
            "{}\n{}",
            String::from_utf8_lossy(&result.stderr),
            String::from_utf8_lossy(&result.stdout)
        );
        assert!(!result.timed_out);
    }
}

#[test]
#[ignore = "requires Windows ConPTY for an isolated native console check"]
fn native_windows_fullscreen_controls_and_terminal_lifetime() {
    for scenario in [
        "interactive",
        "split-paste",
        "delete-current",
        "input-recovery",
        "owner-death",
        "guardian-loss",
        "title-variants",
        "setup-cancel",
        "setup-success",
        "setup-error",
        "startup-removed",
        "startup-splash",
        "startup-fresh",
        "startup-unconfigured-prompt",
        "startup-fallback",
        "startup-fallback-new",
        "startup-key-removed",
        "startup-setup-empty",
        "startup-setup-fresh",
        "auth-panels",
    ] {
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
        assert!(!result.timed_out, "native {scenario} timed out");
        let stdout = String::from_utf8_lossy(&result.stdout);
        for titles in stdout
            .lines()
            .filter(|line| line.starts_with("NATIVE_TITLES"))
        {
            println!("{titles}");
        }
    }
}

#[test]
#[ignore = "requires Windows ConPTY; explicit native input-to-VT latency measurement"]
fn native_windows_input_to_vt_latency() {
    measure("latency-idle", native_pty_source(), "Run");
}

#[test]
#[ignore = "requires Windows ConPTY; explicit menu-to-VT timings with fresh and resumed sessions"]
fn native_windows_menu_latency() {
    for scenario in ["menu-fresh", "menu-resumed"] {
        measure(scenario, native_pty_source(), "Run");
    }
}

#[test]
#[ignore = "requires Windows ConPTY; explicit native wheel-to-VT measurement over a mixed history"]
fn native_windows_scroll_latency() {
    for scenario in ["scroll-latency-80x24", "scroll-latency-160x50"] {
        let source = native_pty_source() + include_str!("native_scroll.cs");
        measure(scenario, source, "RunScroll");
    }
}

/// Runs one ConPTY measurement scenario and prints the host's samples.
fn measure(scenario: &str, source: String, entry: &str) {
    let directory = Directory::new();
    let executable = std::env::current_exe().unwrap();
    let result = native_script::pty(
        source,
        entry,
        &[
            &executable.to_string_lossy(),
            &directory.path().to_string_lossy(),
            scenario,
        ],
        &directory,
        Duration::from_secs(180),
        false,
    );
    assert_eq!(
        result.exit_code,
        Some(0),
        "{scenario}: {}\n{}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(!result.timed_out, "native {scenario} timed out");
    println!("{}", String::from_utf8_lossy(&result.stdout));
}

pub(super) fn restored(path: &std::path::Path) {
    let before = std::fs::read_to_string(path.join("modes.txt")).unwrap();
    let after = probe();
    assert_eq!(
        after.lines().next().unwrap(),
        before,
        "native input/output modes changed"
    );
    let title = std::fs::read_to_string(path.join("title.txt")).unwrap();
    assert_eq!(title_of(&after), title, "console title was not restored");
    assert!(
        after.contains("NATIVE_SHELL_SENTINEL"),
        "main screen was overwritten: {after}"
    );
    assert!(
        !after.contains("Native row"),
        "fullscreen transcript leaked into the shell: {after}"
    );
}

/// A custom title with Unicode, separators and a surrogate pair, which the
/// adapter must restore exactly rather than assume a shell title.
const CUSTOM_TITLE: &str = "Custom β tab | 🙂, kept";

fn title_of(snapshot: &str) -> &str {
    snapshot.lines().nth(3).unwrap_or("")
}

/// The console title, read back through the native API.
pub(super) fn title() -> String {
    title_of(&probe()).to_owned()
}

fn full_width_console() {
    let terminal = Terminal::open().unwrap();
    assert_eq!(title(), "Jecode", "TUI title not set");
    let (width, height) = terminal.size;
    let rows: Vec<_> = (0..height)
        .map(|row| {
            char::from(b'A' + (row % 26) as u8)
                .to_string()
                .repeat(width)
        })
        .collect();
    let frame = crate::tui::view::Frame {
        history: vec![],
        live: rows
            .iter()
            .map(|row| crate::tui::line::Line::new(row, crate::tui::theme::BODY))
            .collect(),
        cursor: Some((height - 1, width - 1)),
        composer: height - 1,
    };
    let output = crate::tui::render::Renderer::new().paint(&frame, width, height);
    write!(io::stdout(), "{output}").unwrap();
    io::stdout().flush().unwrap();
    let snapshot = probe();
    assert_eq!(snapshot.lines().nth(1).unwrap(), rows.concat());
    drop(terminal);
}

#[test]
#[ignore = "private child fixture of the native Windows ConPTY check"]
fn native_console_fixture() {
    let scenario = std::env::var("JECODE_NATIVE_CASE").unwrap();
    if scenario.starts_with("setup-") {
        crate::setup::native_sign_in_fixture(&scenario);
        return;
    }
    let path = std::path::PathBuf::from(std::env::var_os("JECODE_NATIVE_DIR").unwrap());
    if scenario.starts_with("startup-") {
        fixtures::startup(&path, &scenario);
        return;
    }
    if scenario == "verify-owner-death" {
        restored(&path);
        println!("NATIVE_OWNER_RESTORED");
        return;
    }
    println!("NATIVE_SHELL_SENTINEL");
    console_probe::set_title(CUSTOM_TITLE);
    let snapshot = probe();
    std::fs::write(path.join("modes.txt"), snapshot.lines().next().unwrap()).unwrap();
    assert_eq!(title_of(&snapshot), CUSTOM_TITLE);
    std::fs::write(path.join("title.txt"), CUSTOM_TITLE).unwrap();
    if scenario == "title-variants" {
        native_titles::console();
        restored(&path);
        println!("NATIVE_TITLE_VARIANTS_RESTORED");
        return;
    }
    if scenario == "work-cards" {
        native_work_cards::console();
        restored(&path);
        println!("NATIVE_WORK_RESTORED");
        return;
    }
    if scenario == "direct-input" {
        native_direct_input::console(&path);
        restored(&path);
        println!("NATIVE_DIRECT_INPUT_RESTORED");
        return;
    }
    if scenario == "stop-terminal" {
        fixtures::direct_input(&path);
        restored(&path);
        return;
    }
    if scenario.starts_with("idle-") {
        match scenario.as_str() {
            "idle-autosave" => native_idle::autosave(&path),
            "idle-collaboration" => native_idle::collaboration(&path),
            "idle-dispatch" => native_idle::dispatch(&path),
            _ => panic!("Unknown idle fixture {scenario}"),
        }
        restored(&path);
        println!("NATIVE_IDLE_RESTORED");
        return;
    }
    if scenario == "active-long-history" {
        native_active_history::console(&path);
        restored(&path);
        println!("NATIVE_ACTIVE_HISTORY_RESTORED");
        return;
    }
    if scenario == "modes" {
        fixtures::modes(&path);
        restored(&path);
        println!("NATIVE_MODES_RESTORED");
        return;
    }
    if scenario == "auth-panels" {
        native_auth_panels::console();
        restored(&path);
        println!("NATIVE_AUTH_PANELS_VERIFIED");
        return;
    }
    if scenario == "process-panels" {
        native_processes::console();
        restored(&path);
        println!("NATIVE_PROCESS_PANELS_RESTORED");
        return;
    }
    if scenario == "reference-sheets" {
        native_references::console();
        restored(&path);
        println!("NATIVE_REFERENCES_RESTORED");
        return;
    }
    if matches!(scenario.as_str(), "background-light" | "background-native") {
        fixtures::background(&path, &scenario);
        restored(&path);
        return;
    }
    if scenario.starts_with("scroll-latency-") || scenario == "menu-resumed" {
        super::measurement_tests::scroll_fixture(&path);
        restored(&path);
        println!("NATIVE_LATENCY_RESTORED");
        return;
    }
    if matches!(
        scenario.as_str(),
        "latency-idle" | "menu-fresh" | "split-paste"
    ) {
        super::measurement_tests::fixture(&path);
        restored(&path);
        println!("NATIVE_LATENCY_RESTORED");
        return;
    }
    if scenario == "owner-death" {
        let _terminal = Terminal::open().unwrap();
        println!("NATIVE_OWNER_READY");
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }
    if scenario == "guardian-loss" {
        super::recovery_tests::guardian_loss(&path);
        println!("NATIVE_GUARDIAN_RESTORED");
        return;
    }
    if scenario == "delete-current" {
        let fixture = HttpFixture::new(vec![(200, completion("Native completed.", vec![]))]);
        let settings =
            Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
        let config = SessionConfig {
            store: Store::new(path.join("home")),
            settings,
        };
        config.store.save(&config.settings).unwrap();
        let agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(&path).unwrap(),
        );
        crate::tui::launch(
            agent,
            config,
            None,
            Default::default(),
            None,
            Default::default(),
        )
        .unwrap();
        restored(&path);
        assert_eq!(fixture.finish().len(), 1);
        println!("NATIVE_DELETE_RESTORED");
        return;
    }
    if scenario == "input-recovery" {
        super::recovery_tests::fixture(&path);
        restored(&path);
        println!("NATIVE_INPUT_RECOVERY_RESTORED");
        return;
    }
    full_width_console();
    restored(&path);
    println!("NATIVE_FULL_WIDTH_VERIFIED");
    trace_tests::console();
    restored(&path);
    println!("NATIVE_TRACE_VERIFIED");
    activity_tests::console();
    restored(&path);
    println!("NATIVE_ACTIVITY_VERIFIED");
    agents_tests::console();
    restored(&path);
    println!("NATIVE_AGENTS_VERIFIED");
    work_tests::console();
    restored(&path);
    println!("NATIVE_WORK_TOOLS_VERIFIED");
    std::fs::write(path.join("drop me.txt"), "dropped through ConPTY").unwrap();
    let response = (0..100)
        .map(|i| format!("Native row {i:03}\n"))
        .collect::<String>();
    let catalog = crate::json::parse(
        r#"{"data":[{"id":"fixture/model","supported_parameters":["tools"],
        "reasoning":{"supported_efforts":["low","medium","high"]}}]}"#,
    )
    .unwrap();
    let content = (0..30)
        .map(|line| format!("native detail {line:02}\n"))
        .collect::<String>();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call(
                        "native-read",
                        "read",
                        crate::json::Value::object([(
                            "path",
                            crate::json::Value::string("drop me.txt"),
                        )]),
                    ),
                    tool_call(
                        "native-write",
                        "write",
                        crate::json::Value::object([
                            ("path", crate::json::Value::string("native-tool.txt")),
                            ("content", crate::json::Value::string(content)),
                        ]),
                    ),
                ],
            ),
        ),
        (200, completion(&response, vec![])),
        (200, catalog),
    ]);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
    let config = SessionConfig {
        store: Store::new(path.join("home")),
        settings,
    };
    config.store.save(&config.settings).unwrap();
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(&path).unwrap(),
    );
    crate::tui::launch(
        agent,
        config,
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    restored(&path);
    let sessions = crate::sessions::Store::new(path.join("home"), &path)
        .unwrap()
        .list()
        .unwrap()
        .sessions;
    assert_eq!(sessions.len(), 1);
    let saved = crate::sessions::Store::new(path.join("home"), &path)
        .unwrap()
        .fixture_load(&sessions[0].id)
        .unwrap();
    assert_eq!(
        saved.input.draft.text,
        format!("kept draft β🙂{} ", crate::attachments::MARKER)
    );
    assert_eq!(saved.input.draft.attachments[0].name, "drop me.txt");
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].headers[0].starts_with("GET /models?supported_parameters=tools "));
    println!("NATIVE_RESTORED");
}
