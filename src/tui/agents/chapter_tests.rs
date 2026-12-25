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
fn trace_does_not_expose_collaborator_instructions_or_tool_output() {
    let mut state = State::default();
    state.begin_tool_turn();
    state.collaboration_event(receipt(vec![record(1, "running")]));
    state.collaboration_event(event(2, "returned", 1, vec![record(1, "returned")]));
    let trace = all(&state);
    assert!(
        !trace.contains("Implement search") && !trace.contains("src/search.rs"),
        "{trace}"
    );
    assert!(!trace.contains("Search implemented"), "{trace}");
}
