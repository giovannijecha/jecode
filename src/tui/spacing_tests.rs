use super::{
    State,
    activity::Activity,
    line::Line,
    markdown,
    state::{Item, Kind},
    theme::USER_SURFACE,
    view,
};
use crate::{events::Event, json::Value};

#[derive(Clone, Copy, Debug)]
enum Block {
    User,
    Assistant,
    Tool,
}

fn start(state: &mut State, label: &str) {
    state.event(Event::ToolStarted {
        id: label.into(),
        name: "bash".into(),
        arguments: Value::object([("command", Value::string(label))]),
    });
}

fn finish(state: &mut State, label: &str, output: &str) {
    state.event(Event::ToolFinished {
        id: label.into(),
        name: "bash".into(),
        summary: "exit 0".into(),
        result: Value::object([
            ("stdout", Value::string(output)),
            ("exit_code", Value::number(0)),
        ]),
    });
}

fn add(state: &mut State, block: Block, label: &str) {
    match block {
        Block::User => state.message(Kind::User, label),
        Block::Assistant => state.message(Kind::Assistant, label),
        Block::Tool => {
            start(state, label);
            finish(state, label, "");
        }
    }
}

#[test]
fn block_transitions_have_one_neutral_separator_and_no_padding_rows() {
    use Block::*;
    let cases = [
        (User, Assistant, 1),
        (Assistant, User, 1),
        (User, Tool, 1),
        (Tool, User, 1),
        (Assistant, Tool, 1),
        (Tool, Assistant, 1),
        (Assistant, Assistant, 1),
        (User, User, 1),
    ];
    for width in [12, 40, 80] {
        for (before, after, expected) in cases {
            let mut state = State {
                width,
                ..State::default()
            };
            add(&mut state, before, "first");
            add(&mut state, after, "second");
            let blocks = state.rows();
            let left = blocks[0]
                .iter()
                .rposition(|row| !row.plain().trim().is_empty())
                .unwrap();
            let right = blocks[1]
                .iter()
                .position(|row| !row.plain().trim().is_empty())
                .unwrap();
            let blanks = blocks[0][left + 1..]
                .iter()
                .chain(&blocks[1][..right])
                .collect::<Vec<_>>();
            assert_eq!(blanks.len(), expected, "{before:?} -> {after:?}, {width}");
            assert_eq!(
                blanks.iter().filter(|row| row.background.is_none()).count(),
                1
            );
            assert!(blanks.iter().all(|row| row.plain().trim().is_empty()));
            assert!(blocks[0][0].background.is_some() || !blocks[0][0].plain().is_empty());
        }
    }
}

#[test]
fn requests_fill_the_row_including_empty_paragraph_breaks() {
    let mut state = State::default();
    state.message(Kind::User, "one\n\nthree");
    state.message(Kind::Assistant, "answer");
    let blocks = state.rows();
    assert_eq!(blocks[0].len(), 3);
    assert!(
        blocks[0]
            .iter()
            .all(|row| row.background == Some(USER_SURFACE))
    );
    assert_eq!(blocks[0][0].plain(), "→ one");
    assert_eq!(blocks[0][1].plain(), "  ");
    assert_eq!(blocks[0][2].plain(), "  three");
    assert_eq!(blocks[1][0], Line::default());
    assert_eq!(blocks[1][1].plain(), "● answer");
    assert!(blocks[1][1].spans[0].background.is_none());
}

#[test]
fn summary_joins_the_reply_and_composer_but_not_the_next_request() {
    let mut state = State {
        width: 80,
        height: 12,
        ..State::default()
    };
    state.message(Kind::User, "first");
    state.message(Kind::Assistant, &"more\n\n".repeat(12));
    state.turn_summary(
        std::time::Duration::from_secs(3),
        crate::agent::TurnUsage {
            input: None,
            output: None,
            cached: None,
        },
    );
    let frame = view::frame(&state, "model", "directory");
    assert!(frame.live[frame.composer - 2].plain().ends_with("more"));
    assert!(frame.live[frame.composer - 1].plain().contains("3.0s"));
    assert!(frame.live[frame.composer].plain().starts_with('─'));
    assert_eq!(view::capacity(&state, "model", "directory"), frame.composer);
    state.selector = Some(super::selector::Selector::mode(
        Default::default(),
        Default::default(),
    ));
    let panel = view::frame(&state, "model", "directory");
    assert_eq!(panel.live[panel.composer - 1], Line::default());
    assert!(panel.live[panel.composer - 2].plain().contains("3.0s"));
    state.selector = None;
    state.message(Kind::User, "next");
    let rows = state.rows();
    assert_eq!(rows[2].len(), 1);
    assert_eq!(rows[3][0], Line::default());
}

#[test]
fn active_trace_status_copy_rule_input_and_footer_keep_their_slots() {
    for (width, height, footer_rows) in [(52, 16, 2), (120, 30, 1)] {
        let mut state = State {
            width,
            height,
            activity: Some(Activity::new()),
            ..State::default()
        };
        state.message(Kind::Assistant, &"progress\n\n".repeat(height));
        add(&mut state, Block::Tool, "cargo test --locked --offline");
        state.event(Event::Waiting {
            model: "fixture".into(),
        });
        state.copy_notice = Some(super::Feedback::result(
            Kind::Notice,
            "Copied Whole response",
        ));
        let frame = view::frame(&state, "model", "dir");
        let top = frame.composer;
        assert_eq!(frame.live[top - 1], Line::default());
        assert!(frame.live[top - 2].plain().contains("─ tool use ─"));
        let dock = &frame.live[top..];
        assert_eq!(dock.len(), 4 + footer_rows);
        assert!(dock[0].plain().starts_with("Waiting for model"));
        assert!(dock[1].plain().starts_with("─ Copied Whole response"));
        assert!(dock[2].plain().starts_with("→ Queue a message"));
        assert!(dock[3].plain().starts_with('─'));
        assert!(dock[4].plain().contains("dir"));
        assert!(dock.last().unwrap().plain().contains("context"));
        assert_eq!(frame.cursor, Some((top + 2, 2)));
        state.activity = None;
        let idle = view::frame(&state, "model", "dir");
        assert_eq!(idle.composer, top + 1);
        assert_eq!(idle.cursor, frame.cursor);
    }
}

#[test]
fn empty_assistant_updates_leave_tool_blocks_unchanged_and_add_no_rows() {
    let mut state = State::default();
    state.begin_tool_turn();
    start(&mut state, "first");
    finish(&mut state, "first", "one\n\nthree\nfour\nfive\n");
    let original = state.rows();
    for text in ["", " ", "\r\n\t"] {
        state.event(Event::Streaming { text: text.into() });
        state.event(Event::Message { text: text.into() });
        assert_eq!(state.rows(), original);
    }
    assert!(matches!(
        state.items[0],
        Item::Tool {
            result: Some(_),
            ..
        }
    ));
    // Even a retained invisible item must not become the separator's predecessor.
    state.items.push(Item::Text {
        kind: Kind::Assistant,
        text: " \n ".into(),
    });
    start(&mut state, "second");
    finish(&mut state, "second", "second output\n");
    state.finish_tool_turn();
    let rows = state.rows();
    assert!(rows[1].is_empty());
    assert!(rows[0][0].plain().contains("─ tool use ─"));
    assert_eq!(rows[0].len(), 1);
    assert_eq!(rows[2][0], Line::default());
    assert!(rows[2][1].plain().contains("─ tool use ─"));
    assert_eq!(rows[2].len(), 2);
    let response = "\n\nanswer\n \n";
    state.event(Event::Streaming {
        text: response.into(),
    });
    let streamed = state.rows();
    let answer = streamed.last().unwrap();
    assert_eq!(answer.len(), 2); // External separator only.
    assert_eq!(answer[0], Line::default());
    assert_eq!(answer[1].plain(), "● answer");
    state.event(Event::Message {
        text: response.into(),
    });
    assert_eq!(state.rows(), streamed);
    assert!(matches!(state.items.last(), Some(Item::Text { text, .. }) if text == response));
}

#[test]
fn assistant_markdown_groups_headings_and_normalizes_inter_block_margins() {
    let source = "\n# Title\nParagraph\n\n\n- one\n- two\n> quote\n---\nEnd\n \n\t";
    let rows = markdown::render(source, 20);
    let plain = rows.iter().map(Line::plain).collect::<Vec<_>>();
    assert_eq!(
        plain,
        [
            "Title",
            "Paragraph",
            "",
            "• one",
            "• two",
            "",
            "│ quote",
            "",
            &"─".repeat(20),
            "",
            "End"
        ]
    );
    assert_eq!(markdown::render("A\n\n", 20).len(), 1);
    assert_eq!(markdown::render("A\n\nB", 20).len(), 3);
    for empty in ["", "\n\n", " \t\r\n"] {
        assert_eq!(markdown::render(empty, 20), [Line::default()]);
    }
}

#[test]
fn code_rails_preserve_blank_code_lines_without_extra_frame_rows() {
    for language in ["", "rust", "an-unsupported-long-language-name"] {
        let source = format!("before\n```{language}\nfirst\n\nsecond\n```\n\nafter");
        let rows = markdown::render(&source, 10);
        let start = 2 + usize::from(!language.is_empty());
        assert_eq!(rows.len(), start + 5);
        assert!(rows.iter().all(|row| row.background.is_none()));
        assert_eq!(rows[1], Line::default());
        assert_eq!(rows[start].plain(), "│ first");
        assert_eq!(rows[start + 1].plain(), "│ ");
        assert_eq!(rows[start + 2].plain(), "│ second");
        assert_eq!(rows[start + 3], Line::default());
        assert_eq!(rows[start + 4].plain(), "after");
        assert!(super::text::cells(&rows[2].plain()) <= 10);
    }
    let wrapped = markdown::render("```\nabcdefghijkl\n```", 8);
    assert_eq!(wrapped.len(), 3);
    assert!(wrapped.iter().all(|row| row.plain().starts_with("│ ")));
}

#[test]
fn invisible_items_and_feedback_do_not_add_transcript_rows_or_separators() {
    let mut state = State::default();
    state.items.push(Item::Text {
        kind: Kind::Assistant,
        text: " \n".into(),
    });
    state.message(Kind::Assistant, "first");
    state.items.push(Item::Text {
        kind: Kind::Notice,
        text: " \n".into(),
    });
    state.message(Kind::Assistant, "second");
    state.message(Kind::Notice, "local\n\n");
    let rows = state.rows();
    assert!(rows[0].is_empty());
    assert_eq!(rows[1].len(), 1);
    assert!(rows[2].is_empty());
    assert_eq!(rows[3].len(), 2);
    assert_eq!(rows[3][0], Line::default());
    assert_eq!(rows.len(), 4);
    assert_eq!(state.notice.as_ref().unwrap().text, "local\n\n");
}

#[test]
fn the_lower_area_stays_at_the_bottom_with_space_before_notices_activity_and_queue() {
    let mut state = State::default();
    state.message(Kind::Assistant, "answer");
    state.activity = Some(Activity::new());
    state.queue.push("next prompt").unwrap();
    state.notice = Some(super::Feedback::result(Kind::Warning, "notice"));
    let frame = view::frame(&state, "model", "directory");
    assert_eq!(frame.composer, state.height - 5);
    assert_eq!(frame.live[frame.composer - 1], Line::default());
    assert!(
        frame.live[frame.composer + 1]
            .plain()
            .contains("next prompt")
    );
    assert!(frame.live[frame.composer + 3].plain().contains("notice"));
    assert!(frame.live[frame.composer + 1].plain().contains("↑ edit"));
    state.items.clear();
    let empty = view::frame(&state, "model", "directory");
    assert_eq!(empty.composer, frame.composer);
    assert!(
        empty.live[empty.composer + 1]
            .plain()
            .starts_with("─ Queued · next prompt")
    );
}

#[test]
fn a_short_viewport_drops_the_gap_before_displacing_input_or_all_visible_content() {
    for height in 1..=6 {
        let mut state = State {
            height,
            ..State::default()
        };
        state.message(Kind::Assistant, "answer");
        state.editor.insert("draft");
        let frame = view::frame(&state, "model", "directory");
        assert!(frame.live.len() <= height);
        assert!(
            frame.live[frame.cursor.unwrap().0]
                .plain()
                .contains("draft")
        );
        // The dock is four rows: two rules, the draft and the footer.
        if height <= 4 {
            assert_eq!(frame.composer, 0);
        } else {
            // One spare row keeps the answer visible rather than a gap.
            assert_eq!(frame.composer, height - 4);
            assert!(frame.live[0].plain().contains("answer"));
        }
    }
}
