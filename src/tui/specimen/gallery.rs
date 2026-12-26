//! Export synthetic frames from the real composer and transcript, never a user session.
use crate::{
    json::Value,
    tui::{
        line::Line,
        state::{Kind, State},
        theme, view,
    },
};

fn encode(mut line: Line, width: usize) -> Value {
    // Include the painted end of a surfaced line, even on a paragraph break.
    if line.background.is_some() {
        let remaining = width - super::text::cells(&line.plain());
        line.push(&" ".repeat(remaining), theme::BODY);
    }
    Value::Array(
        line.spans
            .iter()
            .map(|span| {
                Value::Array(vec![
                    Value::string(&span.text),
                    Value::string(span.style.to_string()),
                    Value::string(
                        span.background
                            .or(line.background)
                            .unwrap_or_default()
                            .to_string(),
                    ),
                ])
            })
            .collect(),
    )
}

fn conversation(width: usize, height: usize) -> State {
    let mut state = State {
        width,
        height,
        effort: "high".into(),
        ..State::default()
    };
    state.message(Kind::User, "Which mode is used without a saved choice?");
    state.message(Kind::Assistant, "## Selection order\nUse the **saved mode** when available. Otherwise start in `Inspect`.\n\n```rust\nlet mode = saved.unwrap_or(Mode::Inspect);\n```");
    state.turn_summary(
        std::time::Duration::from_secs(2),
        crate::agent::TurnUsage {
            input: Some(18400),
            output: Some(842),
            cached: Some(17296),
        },
    );
    state.context = Some(crate::context::Status {
        tokens: Some(21000),
        capacity: Some(100000),
        auto_compact: 80,
        pending: None,
    });
    state.editor.insert("Check the fallback");
    state
}

fn waiting(width: usize, height: usize) -> State {
    use crate::{
        events::Event,
        tui::{Feedback, activity::Activity},
    };
    let mut state = conversation(width, height);
    state.editor = Default::default();
    state.message(
        Kind::User,
        "Check the fallback.\n\nKeep the saved settings intact.",
    );
    state.message(
        Kind::Assistant,
        "I’ll run the settings tests with a temporary profile.",
    );
    state.activity = Some(Activity::with_elapsed(std::time::Duration::from_secs(8)));
    state.begin_tool_turn();
    state.event(Event::ToolStarted {
        id: "test".into(),
        name: "bash".into(),
        arguments: Value::object([(
            "command",
            Value::string("cargo test --locked --offline settings"),
        )]),
    });
    state.event(Event::ToolFinished {
        id: "test".into(),
        name: "bash".into(),
        summary: "exit 0".into(),
        result: Value::object([("exit_code", Value::number(0))]),
    });
    state.close_tools();
    state.event(Event::Waiting {
        model: "example/model".into(),
    });
    state.copy_notice = Some(Feedback::result(Kind::Notice, "Copied Whole response"));
    state
}

#[test]
#[ignore = "print native frames for local design review"]
fn gallery() {
    for light in [false, true] {
        theme::set_light(light);
        for (width, height) in [(44, 12), (80, 18), (100, 29), (120, 32)] {
            let mut cases = super::catalog_sheets::scenes(width);
            cases.push(("conversation", conversation(width, height)));
            cases.push(("waiting", waiting(width, height)));
            cases.extend(super::composer::states(width));
            cases.push(("question", super::alignment::ask(width)));
            cases.push(("plan", super::alignment::long_plan(width)));
            let mut commands = conversation(width, height);
            commands.selector = Some(crate::tui::selector::Selector::commands(|_| false));
            cases.push(("commands", commands));
            let mut setup = State {
                width,
                height,
                ..State::default()
            };
            setup.selector = Some(view::opening::providers());
            cases.push(("setup", setup));
            for (name, mut state) in cases {
                state.height = height;
                let frame = view::frame(&state, "example/model", "~/Projects/example");
                assert_eq!(frame.live.len(), height);
                for line in &frame.live {
                    assert!(
                        super::text::cells(&line.plain()) <= width,
                        "{name}: {width}"
                    );
                }
                let result = Value::object([
                    ("name", Value::string(name)),
                    ("theme", Value::string(if light { "light" } else { "dark" })),
                    ("width", Value::number(width)),
                    ("height", Value::number(height)),
                    (
                        "rows",
                        Value::Array(
                            frame
                                .live
                                .into_iter()
                                .map(|line| encode(line, width))
                                .collect(),
                        ),
                    ),
                ]);
                println!("@@FRAME {}", result.encode());
            }
        }
    }
    theme::set_light(false);
}
