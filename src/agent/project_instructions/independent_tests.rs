use super::{
    Agent, FILE_NAME,
    snapshot_tests::{failure, fill_to_budget, write_skill},
};
use crate::{
    backend::openrouter::OpenRouter,
    context::{Context, PROJECT_HEADER, SKILLS_HEADER, StateKind},
    json::Value,
    test_support::{Directory, HttpFixture, completion},
    tools::Tools,
};
use std::fs;

fn session(project: &Directory, home: &Directory, fixture: &HttpFixture) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

#[test]
fn only_the_changed_source_extends_the_accepted_prefix_even_across_resume() {
    let project = Directory::new();
    let home = Directory::new();
    let path = project.path().join(FILE_NAME);
    // The body can itself contain a header. It must not be used as a delimiter.
    fs::write(&path, format!("Convention A\n\n{SKILLS_HEADER}")).unwrap();
    write_skill(&home, "First description.");
    let fixture = HttpFixture::new(vec![(200, completion("OK", vec![])); 6]);
    let mut first = session(&project, &home, &fixture);
    first.run_turn("Start", &mut |_| Ok(())).unwrap();
    fs::write(&path, "Convention B").unwrap();
    first.run_turn("Change rules", &mut |_| Ok(())).unwrap();
    first.save_session().unwrap();
    let id = first.sessions().unwrap().id();
    drop(first);
    write_skill(&home, "Second description.");
    let mut agent = session(&project, &home, &fixture);
    agent.resume(&id).unwrap();
    agent.run_turn("Change metadata", &mut |_| Ok(())).unwrap();
    fs::remove_dir_all(home.path().join("skills/audit")).unwrap();
    agent.run_turn("Remove metadata", &mut |_| Ok(())).unwrap();
    fs::remove_file(path).unwrap();
    agent.run_turn("Remove rules", &mut |_| Ok(())).unwrap();
    agent.run_turn("No changes", &mut |_| Ok(())).unwrap();

    let requests = fixture.finish();
    assert_eq!(requests.len(), 6);
    let mut previous: &[Value] = &[];
    for (request, expected) in requests.iter().zip([
        &["Convention A", "First description."][..],
        &["Convention B"],
        &["Second description."],
        &["Personal skills: none"],
        &["AGENTS.md: none"],
        &[],
    ]) {
        let messages = request.body.get("messages").unwrap().as_array().unwrap();
        assert!(messages.starts_with(previous));
        let updates: Vec<_> = messages[previous.len()..]
            .iter()
            .filter_map(|m| m.get("content")?.as_str())
            .filter(|text| text.starts_with(PROJECT_HEADER) || text.starts_with(SKILLS_HEADER))
            .collect();
        assert_eq!(updates.len(), expected.len());
        for (text, marker) in updates.iter().zip(expected) {
            assert!(text.contains(marker));
            assert!(!text.contains("Skill body text"));
            if text.starts_with(PROJECT_HEADER) {
                assert!(!text.contains("skill:audit"));
            } else {
                assert!(!text.contains("Convention"));
            }
        }
        previous = messages;
    }
}

#[test]
fn withdraw_a_source_seen_only_by_the_in_place_summary_after_resume() {
    use crate::context::{AUTO_COMPACT_DEFAULT, threshold};
    const CAPACITY: usize = 60_000;
    let project = Directory::new();
    let home = Directory::new();
    write_skill(&home, "Existing catalog.");
    let path = project.path().join(FILE_NAME);
    let fixture = HttpFixture::new(vec![
        (200, completion("Started.", vec![])),
        (
            200,
            completion("Keep following the temporary rule.", vec![]),
        ),
        (401, failure(401, "Rejected")),
        (200, completion("Done.", vec![])),
    ]);
    let mut first = session(&project, &home, &fixture);
    first.client.fixture_limits(CAPACITY, Some(4096));
    first.run_turn("Start.", &mut |_| Ok(())).unwrap();
    fs::write(&path, "A temporary rule").unwrap();
    fill_to_budget(
        &first,
        "Continue.",
        threshold(CAPACITY, AUTO_COMPACT_DEFAULT),
    );
    let error = first.run_turn("Continue.", &mut |_| Ok(())).unwrap_err();
    assert!(error.contains("Rejected"), "{error}");
    assert!(first.context.latest_state(StateKind::Project).is_none());
    first.save_session().unwrap();
    let id = first.sessions().unwrap().id();
    drop(first);

    fs::remove_file(path).unwrap();
    let mut resumed = session(&project, &home, &fixture);
    resumed.resume(&id).unwrap();
    resumed.run_turn("Retry.", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 4);
    for request in &requests[1..3] {
        assert!(request.body.encode().contains("A temporary rule"));
    }
    let retry = requests[3].body.encode();
    assert!(retry.contains("Keep following the temporary rule."));
    assert!(retry.contains("AGENTS.md: none"));
    assert!(!retry.contains("A temporary rule"));
    assert_eq!(retry.matches("Existing catalog.").count(), 1);
}

#[test]
fn a_retained_source_does_not_hide_a_withdrawal_after_compaction() {
    let project = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.project_instructions = "Still current".into();
    let mut context = Context::default();
    context.anchor_state(2, format!("{SKILLS_HEADER} Old catalog"));
    context.anchor_state(2, format!("{PROJECT_HEADER} Old rules"));
    let rules = agent.pending_snapshots(&context).next().unwrap();
    context.anchor_state(4, rules);
    context.from = 4;
    context.compact_states();
    let restored = Context::parse(Some(&context.value())).unwrap();
    assert_eq!(restored.states.len(), 2);
    assert!(restored.latest_state(StateKind::Project).is_some());
    assert!(restored.latest_state(StateKind::Skills).is_none());
    let pending = agent.pending_snapshots(&restored).collect::<Vec<_>>();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].starts_with(SKILLS_HEADER));
    assert!(pending[0].contains("Personal skills: none"));
}

#[test]
fn a_saved_joint_snapshot_is_not_split_or_mistaken_for_session_state() {
    let project = Directory::new();
    let agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    let joint = "Jecode instruction snapshot. It replaces every earlier instruction snapshot.\n\nProject instructions from AGENTS.md:\n\nOld rules\n\nPersonal skills: old catalog";
    let mut context = Context::default();
    context.anchor_state(2, joint.into());
    context.anchor_state(2, "Mode: Full.".into());
    let mut context = Context::parse(Some(&context.value())).unwrap();
    let original = context.states.clone();
    let replay = crate::context::state_message(&context.states[0].text);
    assert_eq!(replay.get("content").and_then(Value::as_str), Some(joint));
    let updates: Vec<_> = agent.pending_snapshots(&context).collect();
    assert_eq!(updates.len(), 2);
    assert!(updates[0].contains("AGENTS.md: none"));
    assert!(updates[1].contains("Personal skills: none"));
    for update in updates {
        context.anchor_state(4, update);
    }
    assert!(context.states.starts_with(&original));
    assert_eq!(
        context.latest_state(StateKind::Session).unwrap().text,
        "Mode: Full."
    );
    assert!(agent.pending_snapshots(&context).next().is_none());
    context.from = 4;
    context.compact_states();
    assert_eq!(context.states.len(), 2);
    assert!(agent.pending_snapshots(&context).next().is_none());
}
