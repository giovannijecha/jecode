use super::*;
use crate::{agent::ProcessResume, mode::Mode, test_support::request_messages};

fn single(home: &Directory, project: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::for_run(
        Box::new(OpenRouter::fixture(endpoint.into())),
        Tools::new(project.path()).unwrap(),
        Mode::Full,
        ProcessResume::None,
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn content(message: &Value) -> &str {
    message.get("content").and_then(Value::as_str).unwrap()
}

#[test]
fn single_and_tui_resume_each_others_turns_with_original_tool_evidence() {
    let home = Directory::new();
    let project = Directory::new();
    let path = project.path().join("note.txt");
    std::fs::write(&path, "original evidence").unwrap();
    let read = tool_call(
        "read-note",
        "read",
        Value::object([("path", Value::string("note.txt"))]),
    );
    let fixture = HttpFixture::new(vec![
        (200, completion("Reading", vec![read])),
        (200, completion("Note checked", vec![])),
        (200, completion("Summary ready", vec![])),
        (200, completion("Finished", vec![])),
    ]);
    let mut first = single(&home, &project, &fixture.endpoint);
    first.run_turn("Check note.txt", &mut |_| Ok(())).unwrap();
    let id = first.sessions().unwrap().id();
    drop(first);
    std::fs::remove_file(path).unwrap();

    let mut tui = app(&home, &project, &fixture.endpoint);
    submit(&mut tui, "/resume");
    assert_eq!(tui.saved_sessions.len(), 1);
    assert_eq!(tui.saved_sessions[0].id, id);
    tui.input(Decoded::Key(terminal::Key {
        code: 13,
        modifiers: 0,
        character: 0,
    }))
    .unwrap();
    assert_eq!(tui.persistence.as_ref().unwrap().id(), id);
    let rows = tui.state.rows().concat();
    assert!(rows.iter().any(|row| row.plain().contains("Note checked")));
    assert!(tui.state.items.iter().any(|item| matches!(
        item,
        state::Item::Tool { name, result: Some(_), .. } if name == "read"
    )));
    submit(&mut tui, "Summarize it");
    finish(&mut tui);
    drop(tui);

    let mut last = single(&home, &project, &fixture.endpoint);
    last.resume(&id).unwrap();
    last.run_turn("Finish up", &mut |_| Ok(())).unwrap();
    drop(last);

    let requests = fixture.finish();
    assert_eq!(requests.len(), 4);
    let original = request_messages(&requests[1].body);
    let tui = request_messages(&requests[2].body);
    assert_eq!(tui.len(), 6);
    assert_eq!(tui[1..4], original[1..]);
    assert_eq!(content(&tui[1]), "Check note.txt");
    assert_eq!(
        tui[3].get("tool_call_id"),
        Some(&Value::string("read-note"))
    );
    assert!(content(&tui[3]).contains("original evidence"));
    assert_eq!(content(&tui[4]), "Note checked");
    assert_eq!(content(&tui[5]), "Summarize it");
    let last = request_messages(&requests[3].body);
    assert_eq!(last.len(), 8);
    assert_eq!(last[1..6], tui[1..]);
    assert_eq!(content(&last[6]), "Summary ready");
    assert_eq!(content(&last[7]), "Finish up");
}

#[test]
fn another_folder_cannot_pick_or_continue_a_single_run() {
    let home = Directory::new();
    let project = Directory::new();
    let other = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Private answer", vec![]))]);
    let mut first = single(&home, &project, &fixture.endpoint);
    first.run_turn("Private task", &mut |_| Ok(())).unwrap();
    let id = first.sessions().unwrap().id();
    drop(first);

    let mut tui = app(&home, &other, &fixture.endpoint);
    submit(&mut tui, "/resume");
    assert!(tui.saved_sessions.is_empty());
    assert!(
        single(&home, &other, &fixture.endpoint)
            .resume(&id)
            .is_err()
    );
    assert_eq!(fixture.finish().len(), 1);
}
