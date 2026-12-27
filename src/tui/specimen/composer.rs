// The lower area painted by the real composer renderer for review in a native
// terminal: cargo test --locked --offline specimen::composer -- --ignored --nocapture
use std::time::{Duration, Instant};

use crate::context::Status;
use crate::tui::{
    activity::Activity,
    feedback::Feedback,
    line::Line,
    state::{Kind, State},
    theme::{MUTED, STRONG},
    view,
};

const WIDE: usize = 80;
const NARROW: usize = 44;
const MODEL: &str = "anthropic/claude-sonnet-5.5";
const DIRECTORY: &str = r"C:\Projects\example";

/// A provider usage snapshot shown by the footer: 122,400 of 200,000 tokens.
const STATUS: Status = Status {
    tokens: Some(122_400),
    capacity: Some(200_000),
    auto_compact: 80,
    pending: None,
};

fn state(columns: usize) -> State {
    State {
        width: columns,
        effort: "high".into(),
        context: Some(STATUS),
        ..State::default()
    }
}

fn working(state: &mut State, seconds: f64) {
    state.status = "Working…".into();
    let activity = Activity::with_elapsed(Duration::from_secs_f64(seconds));
    state.activity = Some(activity);
}

fn queued(state: &mut State) {
    // One pending draft at a time (B4.3).
    state
        .queue
        .push("also update the README\nand bump the version in Cargo.toml")
        .unwrap();
}

pub(super) fn states(columns: usize) -> Vec<(&'static str, State)> {
    let idle = state(columns);
    let mut reveal = state(columns);
    reveal.advance_write_hint(0);
    reveal.advance_write_hint(9);

    let mut typing = state(columns);
    typing.editor.insert(
        "add rate limiting to /login\nreturn 429 with a Retry-After header\nkeep the window in config\nlog blocked attempts\ncover it with tests\nupdate the docs\nmention it in the changelog",
    );

    let mut variation = state(columns);
    let prefix = "p".repeat(columns.saturating_sub(4));
    variation.editor.insert(&format!("{prefix}葛\u{e0100}Z"));
    // Put the caret on Z at the wrap edge, not on the selector.
    variation.editor.cursor -= 1;

    let mut work = state(columns);
    working(&mut work, 12.4);
    work.editor.insert("next draft");

    let mut queue = state(columns);
    working(&mut queue, 31.7);
    queued(&mut queue);

    let mut long = state(columns);
    working(&mut long, 4252.0);
    queued(&mut long);

    let mut paused = state(columns);
    queued(&mut paused);
    paused.queue.pause();
    paused.editor.insert("run the full test suite");

    let mut stopping = state(columns);
    working(&mut stopping, 48.2);
    stopping.activity.as_mut().unwrap().stopping = true;

    let mut paste = state(columns);
    paste.editor.insert("Review ");
    paste.editor.compose(&"sample line\n".repeat(48), false);

    let mut inspection = state(columns);
    inspection.begin_tool_turn();
    inspection.event(crate::events::Event::ToolStarted {
        id: "read".into(),
        name: "read".into(),
        arguments: crate::json::Value::object([(
            "path",
            crate::json::Value::string("src/main.rs"),
        )]),
    });
    inspection.event(crate::events::Event::ToolFinished {
        id: "read".into(),
        name: "read".into(),
        summary: "Read 1 line".into(),
        result: crate::json::Value::object([(
            "content",
            crate::json::Value::string("1: fn main() {}"),
        )]),
    });
    inspection.finish_tool_turn();

    let mut reconnecting = state(columns);
    working(&mut reconnecting, 64.0);
    reconnecting.progress = Some(
        Feedback::progress(
            Kind::Warning,
            "Reconnecting · attempt 2 · connection reset by peer",
        )
        .until(Instant::now() + Duration::from_millis(3500)),
    );

    let mut unknown = state(columns);
    unknown.context = Some(Status {
        capacity: None,
        ..STATUS
    });
    let mut estimate = state(columns);
    working(&mut estimate, 12.4);
    estimate.context = Some(STATUS.with_estimate(162_000));
    let mut unmeasured = state(columns);
    unmeasured.context = Some(Status {
        tokens: None,
        ..STATUS
    });

    vec![
        ("Idle", idle),
        ("Composer hint reveal", reveal),
        ("Provider usage unknown", unmeasured),
        ("Context capacity unknown", unknown),
        ("Next request estimate as compaction starts", estimate),
        ("Typing a long draft", typing),
        ("Ideographic variation at the wrap edge", variation),
        ("Working", work),
        ("Working with a queued draft", queue),
        ("Working past an hour", long),
        ("Paused draft", paused),
        ("Stopping", stopping),
        ("Folded paste", paste),
        ("Completed turn tools", inspection),
        ("Reconnecting", reconnecting),
    ]
}

fn heading(rows: &mut Vec<(Line, usize)>, title: &str) {
    rows.push((Line::default(), WIDE));
    rows.push((Line::new(title, STRONG.bold()), WIDE));
    rows.push((Line::default(), WIDE));
}

#[test]
#[ignore = "prints the composer specimen for review in a native terminal"]
fn composer() {
    let mut rows = Vec::new();
    for columns in [WIDE, NARROW] {
        heading(&mut rows, &format!("Composer  ·  {columns} columns"));
        for (title, state) in states(columns) {
            rows.push((Line::new(title, MUTED), columns));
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
