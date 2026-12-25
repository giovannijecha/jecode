//! Compare the actual console buffer with the Trace on both terminal profiles.
use super::{Terminal, probe};
use crate::{
    events::Event,
    json::Value,
    tui::{line::Line, render::Renderer, state::State, text, theme, view::Frame},
};
use std::io::{self, Write};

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
                "bash",
                "command",
                "cargo test",
                Value::object([("exit_code", Value::number(7))]),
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
        assert!(rows[0].plain().starts_with("↳ bash cargo test · exit 7"));
        paint_rows(rows, width, height);
    }
    theme::set_light(false);
}

fn paint_rows(rows: Vec<Line>, width: usize, height: usize) {
    assert!(rows.len() <= height);
    let expected: String = (0..height)
        .map(|index| {
            let row = rows.get(index).map_or_else(String::new, |row| row.plain());
            format!(
                "{row}{}",
                " ".repeat(width.saturating_sub(text::cells(&row)))
            )
        })
        .collect();
    let frame = Frame {
        header: vec![],
        history: vec![],
        live: rows,
        cursor: None,
        composer: height - 1,
    };
    let output = Renderer::new().paint(&frame, width, height);
    write!(io::stdout(), "{output}").unwrap();
    io::stdout().flush().unwrap();
    assert_eq!(probe().lines().nth(1).unwrap(), expected);
}
