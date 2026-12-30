use super::*;

#[test]
fn one_draft_is_pending_and_a_second_waits_in_the_composer() {
    let mut queue = Queue::default();
    assert!(queue.is_empty());
    queue.push("first").unwrap();
    assert_eq!(queue.pending(), Some(("first".into(), false)));
    assert_eq!(queue.push("second").unwrap_err(), PENDING);
    assert_eq!(queue.messages(), ["first"]);

    queue.pause();
    assert!(queue.messages().is_empty());
    assert_eq!(queue.pending(), Some(("first".into(), true)));
    assert_eq!(queue.push("second").unwrap_err(), PENDING);
}

#[test]
fn taking_the_draft_back_returns_it_until_the_agent_accepts_it() {
    let mut queue = Queue::default();
    queue.push("queued").unwrap();
    assert_eq!(queue.take().unwrap().text, "queued");
    assert!(queue.is_empty());
    assert!(queue.take().is_none());

    queue.push("accepted").unwrap();
    assert!(!queue.steering());
    assert!(queue.can_steer());
    queue.capture(|queued, paused| {
        assert_eq!(queued, ["accepted"]);
        assert!(paused.is_none());
    });
    // Without steering, the queued draft waits for the next turn.
    assert!(queue.inbox().accept(|_, _| Ok(())).unwrap().is_empty());
    assert!(queue.steer());
    assert!(queue.steering());
    assert_eq!(queue.inbox().accept(|_, _| Ok(())).unwrap(), ["accepted"]);
    assert!(queue.take().is_none());
    assert!(queue.is_empty());
}

#[test]
fn a_paused_draft_is_taken_back_with_its_caret() {
    let mut queue = Queue::default();
    let mut editor = Editor::default();
    editor.insert("paused text");
    editor.cursor = 3;
    queue.paused = Some(editor);
    let taken = queue.take().unwrap();
    assert_eq!((taken.text.as_str(), taken.cursor), ("paused text", 3));
    assert!(queue.is_empty());
}

#[test]
fn parking_joins_text_into_the_one_paused_draft() {
    let mut queue = Queue::default();
    let draft = |text: &str| {
        let mut editor = Editor::default();
        editor.insert(text);
        editor.cursor = 1;
        editor
    };
    queue.park(draft("   "));
    assert!(queue.paused.is_none());
    queue.park(draft("older"));
    assert_eq!(queue.paused.as_ref().unwrap().cursor, 1);
    queue.park(draft("newer"));
    assert_eq!(queue.paused.as_ref().unwrap().text, "older\n\nnewer");
    queue.capture(|queued, paused| {
        assert!(queued.is_empty());
        assert_eq!(paused.unwrap().text, "older\n\nnewer");
    });
}

#[test]
fn only_captured_messages_are_deliverable() {
    let mut queue = Queue::default();
    queue.push("uncaptured").unwrap();
    assert!(queue.steer());
    assert!(queue.inbox().accept(|_, _| Ok(())).unwrap().is_empty());
    queue.capture(|_, _| ());
    assert_eq!(queue.inbox().accept(|_, _| Ok(())).unwrap(), ["uncaptured"]);
}

#[test]
fn reset_replaces_the_pending_draft() {
    let mut queue = Queue::default();
    queue.push("queued").unwrap();
    let mut editor = Editor::default();
    editor.insert("restored");
    queue.reset(Some(editor));
    assert!(queue.messages().is_empty());
    assert_eq!(queue.pending(), Some(("restored".into(), true)));
}

#[test]
fn recorded_prompts_exclude_commands_and_stay_bounded() {
    let mut history = History::default();
    history.restore(vec![
        "legacy prompt".into(),
        "/help".into(),
        "  /resume".into(),
    ]);
    history.record(" /status");
    assert_eq!(history.snapshot(), ["legacy prompt"]);
    for i in 0..60 {
        history.record(i.to_string());
    }
    let saved = history.snapshot();
    assert_eq!(saved.len(), 50);
    assert_eq!(saved[0], "10");
}

#[test]
fn withdrawing_unanswered_input_preserves_earlier_identical_prompts() {
    let mut history = History::default();
    history.record("same");
    history.record("same");
    assert_eq!(history.snapshot(), ["same", "same"]);
    history.withdraw(&["same".into()]);
    assert_eq!(history.snapshot(), ["same"]);
}
