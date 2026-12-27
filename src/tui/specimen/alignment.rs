//! The approved cross-block audit, painted by the Rust renderer.
use crate::{
    backend::Model,
    mode::Mode,
    tui::{
        selector::Selector,
        state::{Kind, State},
        theme::{self, STRONG},
        view,
    },
};

fn state(width: usize) -> State {
    let mut state = State {
        width,
        height: 24,
        ..State::default()
    };
    state.message(Kind::User, "Add CSV export and verify the result.");
    state.message(
        Kind::Assistant,
        "I mapped the report flow and checked the export.",
    );
    state
}

/// A 120-task plan in /todo.
pub(super) fn long_plan(width: usize) -> State {
    let mut state = state(width);
    state.todo_plan = Some(crate::todo::Plan {
        title: "Session storage migration".into(),
        revision: 1,
        tasks: (0..120)
            .map(|index| crate::todo::Task {
                id: format!("t{index}"),
                title: format!("Task {index}"),
                status: if index < 98 { "done" } else { "pending" }.into(),
                note: String::new(),
                agent: None,
            })
            .collect(),
    });
    state.todo_panel = Some(crate::tui::todo::Panel::default());
    state
}

fn models() -> State {
    let mut state = state(40);
    let models = ["sonnet", "opus", "haiku"].map(|name| Model {
        id: format!("fixture/{name}"),
        name: name.into(),
        prompt_price: None,
        completion_price: None,
        efforts: vec![],
    });
    state.selector = Some(Selector::models(&models, false, "fixture/sonnet"));
    state
}

#[test]
#[ignore = "prints approved audit states for review using the Rust renderer"]
fn alignment() {
    let mut done = state(80);
    done.turn_summary(
        std::time::Duration::from_secs(64),
        crate::agent::TurnUsage {
            input: Some(48200),
            output: Some(3200),
            cached: Some(41000),
        },
    );
    let mut mode = state(80);
    mode.selector = Some(Selector::mode(Mode::Inspect, Mode::Inspect));
    let mut light = state(80);
    light.message(
        Kind::Assistant,
        "The terminal keeps its own palette after exit.",
    );
    let scenes = [
        ("Todo, 120 tasks", long_plan(80), false),
        ("Model, primary action and exit", models(), false),
        ("Mode, this conversation", mode, false),
        ("Completion statistics", done, false),
        ("Light inks", light, true),
    ];
    for (title, state, inks) in scenes {
        println!("AUDIT SCENE: {title}");
        theme::set_light(inks);
        let frame = view::frame(&state, "fixture/sonnet", r"C:\Projects\example");
        for line in frame.live {
            println!("{}", line.paint(state.width));
        }
        println!("{}", crate::tui::line::Line::new(" ", STRONG).paint(1));
    }
}
