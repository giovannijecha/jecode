use super::*;

#[test]
fn receipt_during_stream_keeps_an_open_code_block_whole() {
    let mut state = State::default();
    state.begin_tool_turn();
    let opened = "Before\n```rust\nfn first() {}\n";
    let closed = "Before\n```rust\nfn first() {}\nfn second() {}\n```\nAfter";
    state.event(Event::Streaming {
        text: opened.into(),
    });
    state.collaboration_event(receipt(vec![record(1, "running")]));
    state.event(Event::Streaming {
        text: closed.into(),
    });
    state.event(Event::Message {
        text: closed.into(),
    });
    assert_eq!(state.items.len(), 2);
    assert!(matches!(&state.items[0], Item::Tool { name, .. } if name == "collaboration"));
    assert!(matches!(&state.items[1], Item::Text { text, .. } if text == closed));
}

#[test]
fn agent_events_join_the_chapter_they_follow_and_stand_alone_after_prose() {
    let mut state = State {
        width: 100,
        ..State::default()
    };
    state.begin_tool_turn();
    let sent = event(1, "sent", 1, vec![record(1, "running")]);
    state.collaboration_event(labelled(sent, "Update agents"));
    state.event(Event::ToolStarted {
        id: "r1".into(),
        name: "read".into(),
        arguments: Value::object([
            ("path", Value::string("docs/CLI.md")),
            ("work", Value::string("Update agents")),
        ]),
    });
    state.event(Event::ToolFinished {
        id: "r1".into(),
        name: "read".into(),
        summary: "64 lines".into(),
        result: Value::object([("content", Value::string("text"))]),
    });
    let received = event(2, "received", 1, vec![record(1, "running")]);
    state.collaboration_event(received);
    let chapter = all(&state);
    assert!(
        chapter.contains("  WORK   Update agents") && chapter.contains("3 calls"),
        "{chapter}"
    );
    assert!(
        chapter.contains("1 file read · 2 agent events"),
        "{chapter}"
    );
    assert!(chapter.contains("AGENT 1 Assignment v2 sent"), "{chapter}");
    assert!(
        chapter.contains("AGENT 1 Assignment v2 received"),
        "{chapter}"
    );
    state.message(crate::tui::state::Kind::Assistant, "Both run.");
    state.collaboration_event(event(3, "returned", 1, vec![record(1, "returned")]));
    let Some(Item::Tool { arguments, .. }) = state.items.last() else {
        panic!("missing event");
    };
    assert_eq!(arguments.get("lone"), Some(&Value::Bool(true)));
    state.finish_tool_turn();
    state.collaboration_event(event(4, "closed", 1, vec![record(1, "stopped")]));
    assert_eq!(state.toggle_tools(), Some((true, 1)));
    assert!(all(&state).contains("Task · Search part 1"));
}

#[test]
fn ctrl_o_opens_every_agent_event_in_the_chapter_as_its_receipt() {
    let mut state = State {
        width: 100,
        ..State::default()
    };
    state.begin_tool_turn();
    state.collaboration_event(labelled(
        event(1, "sent", 1, vec![record(1, "running")]),
        "Work",
    ));
    state.collaboration_event(labelled(
        event(2, "returned", 1, vec![record(1, "returned")]),
        "Work",
    ));
    state.finish_tool_turn();
    let collapsed = all(&state);
    assert!(collapsed.contains("AGENT 1 Returned"), "{collapsed}");
    assert!(!collapsed.contains("pending review"));
    assert_eq!(state.toggle_tools(), Some((true, 2)));
    let open = all(&state);
    for expected in [
        "Preserve order",
        "Task · Search part 1",
        "Reported files: 1",
        "notes.md",
        "Recorded edits: 1",
        "src/search.rs  +3 −1",
        "Executed checks: 1",
        "bash: search check passed",
        "Report v1:",
        "Search implemented",
        "Pending review by main agent",
    ] {
        assert!(open.contains(expected), "{expected}: {open}");
    }
}

#[test]
fn a_report_and_command_without_edits_do_not_get_a_diff() {
    let mut agent = record(1, "returned");
    set(&mut agent, "files", Value::Array(vec![]));
    set(&mut agent, "tools", Value::Array(vec![]));
    set(
        &mut agent,
        "reported_files",
        Value::Array(vec![Value::string("notes\u{1b}[31m.md")]),
    );
    let mut state = State {
        width: 40,
        ..State::default()
    };
    state.collaboration_event(event(1, "returned", 1, vec![agent]));
    assert!(!all(&state).contains("Recorded edits"));
    state.toggle_tools();
    let rows = state.rows().concat();
    let open = text(&rows);
    assert!(open.contains("notes[ESC][31m.md"), "{open}");
    assert!(open.contains("bash: search check passed"), "{open}");
    assert!(!open.contains("Recorded edits") && !open.contains("+3 −1"));
    assert!(
        rows.iter()
            .all(|row| crate::tui::text::cells(&row.plain()) <= 40)
    );
}

#[test]
fn review_and_close_keep_both_receipts_in_order() {
    let mut agent = record(1, "returned");
    set(&mut agent, "reviewed", Value::Bool(true));
    let mut reviewed = event(1, "reviewed", 1, vec![agent.clone()]);
    set(
        &mut reviewed,
        "details",
        Value::Array(vec![Value::string("Checked ordering")]),
    );
    set(&mut agent, "closed", Value::Bool(true));
    let mut state = State {
        width: 100,
        ..State::default()
    };
    state.begin_tool_turn();
    state.collaboration_event(labelled(reviewed, "Review"));
    state.collaboration_event(labelled(event(2, "closed", 1, vec![agent]), "Review"));
    state.finish_tool_turn();
    let compact = all(&state);
    assert!(compact.contains("2 agent events"), "{compact}");
    assert_eq!(state.toggle_tools(), Some((true, 2)));
    let open = all(&state);
    let (review, close) = open.split_once("#1 Closed").unwrap();
    assert!(review.contains("#1 Reviewed · report v2") && review.contains("Checked ordering"));
    assert!(close.contains("Task · Search part 1"));
}

#[test]
fn failed_checks_are_bad_and_unknown_outcomes_are_warnings() {
    let mut failed = record(2, "returned");
    set(
        &mut failed,
        "checks",
        Value::Array(vec![Value::string("bash: history_groups_by_day failed")]),
    );
    set(
        &mut failed,
        "tools",
        Value::Array(vec![Value::object([
            ("name", Value::string("bash")),
            ("text", Value::string("history_groups_by_day failed")),
            ("result", Value::object([("exit_code", Value::number(1))])),
        ])]),
    );
    let mut state = State {
        width: 100,
        ..State::default()
    };
    state.begin_tool_turn();
    state.collaboration_event(labelled(event(1, "returned", 2, vec![failed]), "Review"));
    state.collaboration_event(labelled(
        event(2, "unknown", 1, vec![record(1, "unknown")]),
        "Review",
    ));
    let rows = state.rows().concat();
    let all = text(&rows);
    assert!(all.contains("2 calls · 1 failed"), "{all}");
    let styled = |needle: &str| {
        rows.iter()
            .flat_map(|row| &row.spans)
            .find(|span| span.text.trim() == needle)
            .map(|span| span.style)
    };
    assert_eq!(styled("failed"), Some(BAD));
    assert!(!all.contains("exit 1"));
    assert_eq!(styled("outcome unknown"), Some(WARNING));
    assert!(!all.contains("history_groups_by_day failed"));
}
