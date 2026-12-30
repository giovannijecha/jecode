//! Compare the console buffer with the tool divider on both terminal profiles.
use super::Terminal;
use crate::{
    events::Event,
    json::Value,
    tui::{render::Renderer, state::State, theme},
};

pub(super) fn console() {
    let terminal = Terminal::open().unwrap();
    let (width, height) = terminal.size;
    for light in [false, true] {
        theme::set_light(light);
        let mut state = State {
            width,
            height,
            ..State::default()
        };
        state.begin_tool_turn();
        for (name, key, target, result) in [
            ("read", "path", "src/lib.rs", Value::object([])),
            (
                "execute",
                "executable",
                "cargo",
                Value::object([
                    ("status", Value::string("completed")),
                    ("root_exit_code", Value::number(7)),
                ]),
            ),
            ("write", "path", "report.txt", Value::object([])),
        ] {
            state.event(Event::ToolStarted {
                id: name.into(),
                name: name.into(),
                arguments: Value::object([(key, Value::string(target))]),
            });
            state.event(Event::ToolFinished {
                id: name.into(),
                name: name.into(),
                summary: String::new(),
                result,
            });
        }
        let rows: Vec<_> = state.rows().into_iter().flatten().collect();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].plain().contains("─ tool use · 3 ─"));
        super::paint(&mut Renderer::new(), rows, width, height);
    }
    super::mark_tests::console(&mut Renderer::new(), width, height);
    theme::set_light(false);
}
