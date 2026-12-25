use super::{Terminal, probe};
use crate::tui::{render::Renderer, selector::Selector, state::State, view};
use std::io::{self, Write};

pub(super) fn console() {
    let terminal = Terminal::open().unwrap();
    let (width, height) = terminal.size;
    let account = crate::auth::Account {
        id: "fixture-claude".into(),
        identity: "fixture-claude".into(),
        label: "claude.account@example.test".into(),
        detail: String::new(),
        enabled: true,
    };
    let endpoint = "http://127.0.0.1:1";
    let services = [
        crate::backend::Services::fixture(endpoint),
        crate::backend::Services::from_service(crate::backend::openai::Api::fixture_api_key(
            "fixture-openai-key",
            endpoint,
        )),
        crate::backend::Services::from_service(crate::backend::anthropic::Api::fixture_api_key(
            "fixture-anthropic-key",
            endpoint,
        )),
        crate::backend::Services::from_service(crate::backend::openai::Api::fixture(
            crate::auth::openai::Session::fixture("fixture-chatgpt-token"),
            endpoint,
        )),
        crate::backend::Services::from_service(crate::backend::anthropic::Api::fixture(
            crate::auth::anthropic::Session::fixture("fixture-claude-token"),
            endpoint,
        )),
    ];
    for columns in [44, width] {
        let mut loading = Selector::loading(
            "Continue with Claude",
            "Waiting for Claude sign-in… · Open in browser: https://example.test/authorize",
            false,
        );
        loading.parent = Some("Anthropic");
        for (menu, expected) in [
            (
                Selector::providers(&services[..3], false, "openrouter", "anthropic"),
                "OpenAI API",
            ),
            (
                Selector::providers(&services[3..], true, "openrouter", "anthropic"),
                "Anthropic",
            ),
            (
                Selector::access_methods(
                    &[
                        ("openrouter", true),
                        ("openai-api", false),
                        ("anthropic-api", true),
                    ],
                    [Some(1), Some(0)],
                ),
                "Anthropic API",
            ),
            (Selector::key("openai-api"), "OpenAI API key"),
            (
                Selector::accounts(
                    "anthropic",
                    std::slice::from_ref(&account),
                    Some("fixture-claude"),
                ),
                "claude.account@example.test",
            ),
            (loading, "Continue with Claude"),
        ] {
            let state = State {
                width: columns,
                height,
                selector: Some(menu),
                ..State::default()
            };
            paint(&state, expected, columns, height);
        }
        let state = State {
            width: columns,
            height,
            selector: Some(Selector::accounts(
                "anthropic",
                std::slice::from_ref(&account),
                None,
            )),
            ..State::default()
        };
        paint(&state, "Anthropic", columns, height);
        let shown = probe();
        for action in ["Enter use", "Tab usage", "Ctrl+D sign out"] {
            assert!(
                shown.contains(action),
                "missing {action} at {columns} columns"
            );
        }
        assert!(!shown.contains("Sign out of this account?"));
        // Only a configured key offers direct removal.
        for saved in [true, false] {
            let state = State {
                width: columns,
                height,
                selector: Some(Selector::access_methods(
                    &[("openrouter", saved)],
                    [Some(1), Some(0)],
                )),
                ..State::default()
            };
            paint(&state, "OpenRouter", columns, height);
            let shown = probe();
            assert_eq!(shown.contains("Ctrl+D remove"), saved);
            assert!(!shown.contains("Remove this saved key?"));
        }
        // The CLI reference still lists the resume command.
        let mut help = crate::tui::information::Information::help();
        help.section = 2;
        let state = State {
            width: columns,
            height,
            information: Some(help),
            ..State::default()
        };
        paint(&state, "jecode resume", columns, height);
    }
    drop(terminal);
}

fn paint(state: &State, expected: &str, columns: usize, height: usize) {
    let frame = view::frame(state, "fixture/model", "project");
    assert!(
        frame
            .live
            .iter()
            .any(|line| line.plain().contains(expected)),
        "Missing {expected} at {columns} columns"
    );
    write!(
        io::stdout(),
        "{}",
        Renderer::new().paint(&frame, columns, height)
    )
    .unwrap();
    io::stdout().flush().unwrap();
    assert!(
        probe().contains(expected),
        "native panel did not paint {expected}"
    );
}
