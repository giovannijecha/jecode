use super::*;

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
