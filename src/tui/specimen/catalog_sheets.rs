//! Deterministic native sheets for checking the design catalog's synthetic views.
use crate::{
    backend::Model,
    copy::Target,
    effort::Effort,
    sessions::Summary,
    tui::{information::Information, selector::Selector, state::State, theme, view},
};

const MODEL: &str = "deepseek/deepseek-v4";
const DIRECTORY: &str = r"C:\Projects\example";

fn base(columns: usize) -> State {
    State {
        width: columns,
        height: 32,
        effort: "high".into(),
        ..State::default()
    }
}

fn selector(columns: usize, menu: Selector) -> State {
    let mut state = base(columns);
    state.selector = Some(menu);
    state
}

fn information(columns: usize, info: Information) -> State {
    let mut state = base(columns);
    state.information = Some(info);
    state
}

fn scenes(columns: usize) -> Vec<(&'static str, State)> {
    let mut loading = Selector::loading("Model", "Loading model catalog…", false);
    loading.context = "this conversation".into();
    let model = Model {
        id: MODEL.into(),
        name: MODEL.into(),
        prompt_price: None,
        completion_price: None,
        efforts: vec![Effort::Default, Effort::Low, Effort::Medium, Effort::High],
    };
    let now = crate::sessions::now();
    let sessions = [
        ("K7M2AX", 3, 0),
        ("P4Y6TD", 1, 1),
        ("R3Z8QN", 2, 2),
        ("A7T5YQ", 5, 3),
        ("V6H9BX", 1, 6),
        ("D3P5GK", 8, 14),
    ]
    .map(|(code, prompts, days)| Summary {
        id: format!("fixture-{code}"),
        code: code.into(),
        created: 1_794_907_800_000 - days * 86_400_000,
        prompts,
        title: String::new(),
        preview: match code {
            "P4Y6TD" => "Add the sleep test",
            "R3Z8QN" => "Why does the dashboard flash on load?",
            _ => "Fix the session expiry check in auth",
        }
        .into(),
        updated: now - days * 86_400_000,
        backend: "openrouter".into(),
        model: MODEL.into(),
    });
    let mut deleting = Selector::sessions(&sessions, &sessions[0].id);
    deleting.move_selection(false);
    deleting.toggle_delete();
    vec![
        ("modelLoading", selector(columns, loading)),
        (
            "effort",
            selector(
                columns,
                Selector::efforts(model.clone(), false, Effort::High),
            ),
        ),
        (
            "defaultEffort",
            selector(columns, Selector::efforts(model, true, Effort::Medium)),
        ),
        (
            "settings",
            selector(
                columns,
                Selector::settings(
                    "anthropic/claude-sonnet-5.5",
                    Effort::High,
                    80,
                    Default::default(),
                    Default::default(),
                    Default::default(),
                ),
            ),
        ),
        (
            "skillsInfo",
            information(
                columns,
                Information::new(
                    "Skills".into(),
                    vec![
                        (
                            "code-review".into(),
                            "Review changes for actionable defects".into(),
                        ),
                        ("debugging".into(), "Investigate an observed failure".into()),
                        ("Skipped".into(), "broken skill metadata".into()),
                    ],
                )
                .aside("2 available skills · 1 skipped"),
            ),
        ),
        (
            "tmpInfo",
            information(
                columns,
                Information::new(
                    "Temporary files".into(),
                    vec![
                        ("Path".into(), r"C:\Projects\example\.jecode\tmp".into()),
                        ("Files".into(), "3".into()),
                        ("Directories".into(), "1".into()),
                        ("Size".into(), "1280 bytes".into()),
                        (
                            "Retention".into(),
                            "Kept until /tmp clean, including after resume".into(),
                        ),
                    ],
                )
                .context("this session"),
            ),
        ),
        (
            "copy",
            selector(
                columns,
                Selector::copy(&[
                    Target {
                        name: "Last response".into(),
                        text: "The limiter now returns 429.".into(),
                    },
                    Target {
                        name: "Code block · rust".into(),
                        text: "const LOGIN_LIMIT: u32 = 10;".into(),
                    },
                ]),
            ),
        ),
        (
            "resume",
            selector(columns, Selector::sessions(&sessions[..2], &sessions[0].id)),
        ),
        ("resumeDeleting", selector(columns, deleting)),
    ]
}

#[test]
#[ignore = "prints current native sheets for catalog parity"]
fn catalog_sheets() {
    for (palette, light) in [("dark", false), ("light", true)] {
        theme::set_light(light);
        for columns in [44, 80, 120] {
            for (id, state) in scenes(columns) {
                println!("@@ {id} {columns} {palette}");
                for line in view::composer_frame(&state, MODEL, DIRECTORY).live {
                    println!("|{}", line.plain().trim_end());
                }
                println!("@@END");
            }
        }
    }
    theme::set_light(false);
}
