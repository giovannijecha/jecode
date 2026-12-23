//! Run with: cargo test --locked --offline specimen::modes -- --ignored --nocapture
use crate::mode::Mode;
use crate::tui::{
    line::Line,
    selector::Selector,
    state::State,
    theme::{MUTED, STRONG},
    view,
};

const WIDE: usize = 80;
const NARROW: usize = 44;
const HEIGHT: usize = 30;
const MODEL: &str = "anthropic/claude-sonnet-5.5";
const DIRECTORY: &str = r"C:\Projects\example";

fn state(columns: usize) -> State {
    State {
        width: columns,
        height: HEIGHT,
        effort: "high".into(),
        ..State::default()
    }
}

fn states(columns: usize) -> [(&'static str, State); 4] {
    let mut full = state(columns);
    full.mode = Mode::Full;
    let mut current = state(columns);
    current.selector = Some(Selector::mode(Mode::Inspect, Mode::Full));
    let mut defaults = state(columns);
    defaults.selector = Some(Selector::default_mode(Mode::Full));
    [
        ("Inspect", state(columns)),
        ("Full", full),
        ("/mode", current),
        ("Settings › Default mode", defaults),
    ]
}

fn heading(rows: &mut Vec<(Line, usize)>, title: &str) {
    rows.push((Line::default(), WIDE));
    rows.push((Line::new(title, STRONG.bold()), WIDE));
    rows.push((Line::default(), WIDE));
}

#[test]
#[ignore = "prints the modes specimen for review in a native terminal"]
fn modes() {
    let mut rows = Vec::new();
    for columns in [WIDE, NARROW] {
        heading(&mut rows, &format!("Mode  ·  {columns} columns"));
        for (title, state) in states(columns) {
            rows.push((Line::new(title, MUTED), columns));
            rows.push((Line::default(), columns));
            for line in view::composer_frame(&state, MODEL, DIRECTORY).live {
                rows.push((line, columns));
            }
            rows.push((Line::default(), columns));
        }
    }
    let painted: String = rows
        .iter()
        .map(|(line, columns)| format!("{}\n", line.paint(*columns)))
        .collect();
    print!("{painted}");
}
