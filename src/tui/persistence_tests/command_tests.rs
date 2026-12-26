use super::*;

#[test]
fn resume_keeps_traces_separate_across_context_compaction() {
    let home = Directory::new();
    let directory = Directory::new();
    let endpoint = "http://127.0.0.1:1/chat/completions";
    let first = app(&home, &directory, endpoint);
    let agent = first.agent.as_ref().unwrap();
    let messages = &first.archive.messages;
    messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Read both files")),
    ]));
    let read = |path: &str| {
        let call = crate::test_support::stored_tool_call(
            path,
            "read",
            Value::object([("path", Value::string(path))]),
        );
        messages.lock().unwrap().extend([
            Value::object([
                ("role", Value::string("assistant")),
                ("tool_calls", Value::Array(vec![call])),
            ]),
            Value::object([
                ("role", Value::string("tool")),
                ("tool_call_id", Value::string(path)),
                ("content", Value::string("{}")),
            ]),
        ]);
    };
    read("first.rs");
    agent.record_local("Context compaction", "Conversation summary prepared");
    read("second.rs");
    agent.save_session().unwrap();
    let id = first.persistence.as_ref().unwrap().id();
    drop(first);

    let mut resumed = app(&home, &directory, endpoint);
    resumed.resume_session(&id);
    assert_eq!(resumed.persistence.as_ref().unwrap().id(), id);
    let rows = resumed.state.rows().concat();
    let traces: Vec<_> = rows
        .iter()
        .map(line::Line::plain)
        .filter(|s| s.starts_with('↳'))
        .collect();
    assert_eq!(traces.len(), 2, "{traces:?}");
    assert!(traces[0].contains("first.rs"));
    assert!(traces[1].contains("second.rs"));
}

#[test]
fn loaded_skill_trace_replays_from_tool_history_after_resume() {
    let home = Directory::new();
    let directory = Directory::new();
    let skill = home.path().join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Inspect a change.\n---\n\n# Review\nCheck changes.\n",
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Loading the skill.",
                vec![tool_call(
                    "skill-read",
                    "read",
                    Value::object([("path", Value::string("skill:review"))]),
                )],
            ),
        ),
        (200, completion("Done.", vec![])),
    ]);
    let mut first = app(&home, &directory, &fixture.endpoint);
    submit(&mut first, "Read the review skill");
    finish(&mut first);
    let rendered = first
        .state
        .rows()
        .into_iter()
        .flatten()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("review"), "{rendered}");
    assert!(rendered.contains("↳"), "{rendered}");
    let id = first.persistence.as_ref().unwrap().id();
    drop(first);
    assert_eq!(fixture.finish().len(), 2);

    let mut resumed = app(&home, &directory, "http://127.0.0.1:1/chat/completions");
    resumed.resume_session(&id);
    let rows = resumed
        .state
        .rows()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    assert!(rows.iter().any(|row| row.plain().contains("review")));
    assert!(rows.iter().any(|row| row.plain().contains("↳")));
    assert!(
        rows.iter()
            .filter(|row| row.plain().starts_with('↳'))
            .all(|row| row.background.is_none())
    );
}
