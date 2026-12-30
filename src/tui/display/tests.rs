use super::*;
use crate::events::Event;
use crate::tui::state::Kind;
use crate::tui::theme::BODY;

fn ready(display: &mut Display, state: &State) {
    for _ in 0..100 {
        display.update(state, "fixture/model", "project", Instant::now());
        if !display.working {
            return;
        }
    }
    panic!("display did not finish its bounded layout");
}

#[test]
fn cold_history_shows_the_latest_page_and_honors_an_early_jump_to_start() {
    let mut state = State {
        width: 60,
        height: 18,
        ..State::default()
    };
    for i in 0..400 {
        state.message(Kind::Assistant, &format!("Answer {i}."));
    }
    let mut display = Display::new((state.width, state.height));
    let draw =
        |display: &mut Display| display.update(&state, "fixture/model", "project", Instant::now());
    assert!(draw(&mut display).contains("Answer 399."));
    assert!(display.working);
    display.scroll(Scroll::Rows(-3));
    draw(&mut display);
    assert_eq!(display.below, 3);
    let anchored = display.visible.clone();
    draw(&mut display);
    assert_eq!(display.visible, anchored);
    display.scroll(Scroll::Start);
    ready(&mut display, &state);
    assert_eq!(display.visible[0].plain(), "● Answer 0.");
    assert_eq!(&display.layout.blocks[1..], state.rows());
    display.scroll(Scroll::End);
    assert!(draw(&mut display).contains("Answer 399."));
}

#[test]
fn cold_scroll_waits_for_a_long_answer_even_with_few_items() {
    let mut state = State {
        width: 80,
        height: 20,
        ..State::default()
    };
    state.message(Kind::User, "First question");
    state.message(Kind::Assistant, &"Old row.  \n".repeat(1600));
    state.message(Kind::User, "Next question");
    state.message(Kind::Assistant, "Latest answer");
    let mut display = Display::new((state.width, state.height));
    let first = display.update(&state, "fixture", "project", Instant::now());
    assert!(first.contains("Latest answer") && display.working);
    display.scroll(Scroll::Rows(-3));
    ready(&mut display, &state);
    assert_eq!(display.below, 3);
    assert_eq!(&display.layout.blocks[1..], state.rows());
}

#[test]
fn cold_scroll_before_the_first_frame_belongs_to_the_new_display() {
    let mut state = State::default();
    for i in 0..200 {
        state.message(Kind::Assistant, &format!("Answer {i}."));
    }
    let mut display = Display::new((state.width, state.height));
    display.scroll(Scroll::Start);
    ready(&mut display, &state);
    assert_eq!(display.visible[0].plain(), "● Answer 0.");
    state.clear();
    state.message(Kind::Assistant, "Next conversation");
    ready(&mut display, &state);
    assert!(!display.reading());
}

#[test]
fn cold_scroll_waits_for_rows_that_are_not_built_yet() {
    let mut state = State {
        width: 80,
        height: 60,
        ..State::default()
    };
    for i in 0..400 {
        state.message(Kind::User, &format!("Old {i}"));
    }
    state.message(Kind::Assistant, &"A line.  \n".repeat(1600));
    for i in 0..20 {
        state.message(Kind::Assistant, &format!("New {i}"));
    }
    for (request, expected) in [(Scroll::Rows(-3), 3), (Scroll::Page(true), 54)] {
        let mut display = Display::new((state.width, state.height));
        let first = display.update(&state, "fixture/model", "project", Instant::now());
        assert!(first.contains("New 19") && display.visible.len() < 55);
        display.scroll(request);
        ready(&mut display, &state);
        assert_eq!(display.below, expected);
        let mut control = Display::new((state.width, state.height));
        ready(&mut control, &state);
        control.scroll(request);
        ready(&mut control, &state);
        assert_eq!(display.visible, control.visible);
    }
}

#[test]
fn only_the_visible_summary_can_join_the_draft_rule() {
    let mut state = State {
        width: 80,
        height: 16,
        ..State::default()
    };
    state.message(Kind::Assistant, &"Item  \n".repeat(40));
    state.turn_summary(
        Duration::from_secs(2),
        crate::agent::TurnUsage {
            input: None,
            output: None,
            cached: None,
        },
    );
    let mut display = Display::new((state.width, state.height));
    let mut screen = crate::tui::test_screen::Screen::new(state.width, state.height);
    for (request, below) in [
        (Scroll::End, 0),
        (Scroll::Rows(-3), 3),
        (Scroll::Rows(3), 0),
        (Scroll::Start, 30),
        (Scroll::End, 0),
    ] {
        display.scroll(request);
        screen.feed(&display.update(&state, "fixture/model", "project", Instant::now()));
        let shown = screen.visible();
        let rows: Vec<_> = shown.lines().map(str::trim).collect();
        assert_eq!(display.below, below, "{shown}");
        assert_eq!(rows[11], if below == 0 { "2.0s" } else { "" }, "{shown}");
        assert!(rows[12].starts_with('─'));
    }
}

#[test]
fn reading_owns_the_lower_rule_and_never_moves_the_input() {
    for width in [3, 8, 24, 44, 80, 120] {
        let mut state = State {
            width,
            height: 12,
            ..State::default()
        };
        state.queue.push("waiting").unwrap();
        let mut f = view::frame(&state, "fixture", "dir");
        let caret = f.cursor;
        view::reading(&mut f, &state, 16, true);
        assert_eq!(f.cursor, caret);
        assert!(
            f.live
                .iter()
                .all(|l| crate::tui::text::cells(&l.plain()) <= width)
        );
        if width >= 44 {
            let row = caret.unwrap().0;
            assert!(f.live[row - 1].plain().contains("Queued"));
            let lower = f.live[row + 1].plain();
            assert!(
                lower.contains("16 below · new") && lower.contains("Alt+End"),
                "{lower}"
            );
        }
    }
}

#[test]
fn open_panel_during_readback_owns_both_rules_until_closed() {
    let mut state = State::default();
    state.message(
        Kind::Assistant,
        &(0..60)
            .map(|index| format!("Row {index:02}  \n"))
            .collect::<String>(),
    );
    state.activity = Some(crate::tui::activity::Activity::new());
    state.selector = Some(crate::tui::selector::Selector::mode(
        Default::default(),
        Default::default(),
    ));
    let mut display = Display::new((state.width, state.height));
    ready(&mut display, &state);
    display.scroll(Scroll::Page(true));
    let reading = display.update(&state, "fixture/model", "fixture", Instant::now());
    assert!(!reading.contains("Alt+End"), "{reading}");
    let panel = view::composer_frame(&state, "fixture/model", "fixture")
        .live
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(panel.contains("Esc close"), "{panel}");
    assert!(!panel.contains("Esc interrupt"), "{panel}");
    assert_eq!(panel.matches("Esc").count(), 1, "{panel}");
}

#[test]
fn back_to_bottom_only_requests_the_end_while_reading() {
    let mut display = Display::new((40, 20));
    let blocks: Vec<_> = (0..20)
        .map(|index| vec![Line::new(&index.to_string(), BODY)])
        .collect();
    assert!(!display.back_to_bottom());
    display.viewport.view(&blocks, &[], 5);
    display.scroll(Scroll::Page(true));
    assert!(display.viewport.view(&blocks, &[], 5).reading);
    assert!(display.back_to_bottom());
    assert!(!display.viewport.view(&blocks, &[], 5).reading);
    assert!(!display.back_to_bottom());
}

#[test]
fn badge_appears_above_the_composer_only_while_reading() {
    let mut state = State::default();
    state.message(
        Kind::Assistant,
        &(0..60)
            .map(|index| format!("Row {index:02}  \n"))
            .collect::<String>(),
    );
    let mut display = Display::new((state.width, state.height));
    let now = Instant::now();
    let initial = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(!initial.contains("back to bottom"));
    display.scroll(Scroll::Page(true));
    let reading = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(reading.contains("Alt+End") && reading.contains(" latest"));
    assert!(display.back_to_bottom());
    let following = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(!following.contains("back to bottom"));
}

#[test]
fn the_reading_row_marks_new_output_but_not_a_reflow() {
    let mut state = State::default();
    state.message(
        Kind::Assistant,
        &(0..60)
            .map(|index| format!("Row {index:02}  \n"))
            .collect::<String>(),
    );
    let mut display = Display::new((state.width, state.height));
    let now = Instant::now();
    display.update(&state, "fixture/model", "fixture directory", now);
    display.scroll(Scroll::Page(true));
    let reading = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(reading.contains(" below"));
    assert!(!reading.contains("· new"));
    assert!(display.below > 0);
    let below = display.below;

    state.width += 7;
    let reflowed = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(!reflowed.contains("· new"));
    assert!(!display.fresh);

    state.message(Kind::Assistant, "A later answer.");
    let fresh = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(fresh.contains("· new"));
    assert!(display.fresh && display.below > below);

    assert!(display.back_to_bottom());
    display.update(&state, "fixture/model", "fixture directory", now);
    display.scroll(Scroll::Page(true));
    let again = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(!again.contains("· new"));
}

#[test]
fn streaming_more_text_on_the_same_row_marks_new_output_while_reading() {
    let mut state = State::default();
    state.message(Kind::Assistant, &"Earlier answer.\n".repeat(80));
    state.event(Event::Streaming {
        text: "first".into(),
    });
    let mut display = Display::new((state.width, state.height));
    ready(&mut display, &state);
    display.scroll(Scroll::Page(true));
    ready(&mut display, &state);
    let below = display.below;
    assert!(!display.fresh);

    state.event(Event::Streaming {
        text: "first more".into(),
    });
    ready(&mut display, &state);
    assert_eq!(display.below, below);
    assert!(display.fresh);
}

#[test]
fn short_conversations_do_not_show_a_badge_after_scroll_start() {
    let mut state = State::default();
    state.message(Kind::Assistant, "A short answer.");
    let mut display = Display::new((state.width, state.height));
    let now = Instant::now();
    display.update(&state, "fixture/model", "fixture directory", now);
    display.scroll(Scroll::Start);
    let output = display.update(&state, "fixture/model", "fixture directory", now);
    assert!(!output.contains("back to bottom"));
    assert!(!display.back_to_bottom());
}

#[test]
fn reading_does_not_replace_a_rule_in_the_draft_or_hide_recovery() {
    use crate::tui::{Feedback, feedback::Ending};
    let mut state = State::default();
    state.editor.insert("first\n─ my own separator\nlast");
    state.editor.cursor = 0;
    state.queue.push("waiting").unwrap();
    state.notify_copy(Feedback::result(Kind::Notice, "Copied"));
    state.notify(Feedback::ending(Ending::Failed, "Invalid key").action("/settings", "update key"));
    let mut frame = view::frame(&state, "fixture", "dir");
    view::reading(&mut frame, &state, 16, true);
    let row = frame.cursor.unwrap().0;
    assert!(
        frame.live[row + 1]
            .plain()
            .starts_with("  ─ my own separator")
    );
    assert!(frame.live[row + 3].plain().contains("16 below"));
    assert!(
        frame
            .live
            .iter()
            .any(|l| l.plain().contains("/settings update key"))
    );
    state.discard_brief();
    assert!(state.copy_notice.is_none() && state.ending.is_some());
}
