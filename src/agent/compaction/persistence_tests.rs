use super::*;
use crate::test_support::{Directory, HttpFixture, completion};

#[test]
fn failed_compaction_checkpoint_cannot_be_saved_later() {
    let directory = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        completion("Earlier findings preserved.", vec![]),
    )]);
    let mut agent = Agent::new(
        crate::backend::openrouter::OpenRouter::fixture(fixture.endpoint.clone()),
        crate::tools::Tools::new(directory.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
        .prepare_turn("Inspect; preserve protected.txt.")
        .unwrap();
    let message = |role: &str, content: &str| {
        Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(content)),
        ])
    };
    agent.messages.lock().unwrap().extend([
        message(
            "assistant",
            &"Earlier findings ".repeat(crate::tools::encoded_size() / 8),
        ),
        message("user", "Check the dates next."),
    ]);
    let fixed = agent.current_system_message().encode().len()
        + crate::tools::encoded_size()
        + agent.request_environment().len();
    let limits = Limits::new((fixed + 8192).div_ceil(4) * 5, Some(4096));
    agent.save_session().unwrap();
    let handle = agent.sessions().unwrap();
    let previous = agent.context.value();
    let journal = handle.store().fixture_journal(&handle.id());
    let original_permissions = std::fs::metadata(&journal).unwrap().permissions();
    let mut readonly = original_permissions.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&journal, readonly).unwrap();
    let result = agent.compact_if_needed(Some(limits), true, &mut |event| {
        assert!(!matches!(event, Event::ContextCompacted { .. }));
        Ok(())
    });
    std::fs::set_permissions(&journal, original_permissions).unwrap();
    let error = result.unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    assert_eq!(agent.context.value(), previous);
    assert_eq!(handle.snapshot().context.value(), previous);
    assert!(!agent.events.lock().unwrap().iter().any(is_compaction));
    agent.save_session().unwrap();
    let saved = handle.store().fixture_load(&handle.id()).unwrap();
    assert_eq!(saved.context.value(), previous);
    assert!(!saved.events.iter().any(is_compaction));
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn goal_is_read_from_saved_state_even_when_the_summary_omits_it() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Older findings retained.", vec![]))]);
    let mut agent = Agent::new(
        crate::backend::openrouter::OpenRouter::fixture(fixture.endpoint.clone()),
        crate::tools::Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
        .goals()
        .create("Keep every migration test green")
        .unwrap();
    agent
        .prepare_turn("Inspect the recorded test results")
        .unwrap();
    agent
        .messages
        .lock()
        .unwrap()
        .extend(crate::test_support::prior_compactable_exchange(24_000));
    let limits = Limits::new(agent.fixture_capacity(16_000, 80), Some(4096));
    let compacted = agent
        .compact_if_needed(Some(limits), true, &mut |_| Ok(()))
        .unwrap();
    assert!(compacted);
    assert!(
        !agent
            .context
            .summary
            .contains("Keep every migration test green")
    );
    agent.checkpoint(Stage::Ready).unwrap();
    let id = agent.sessions().unwrap().id();
    drop(agent);
    let mut reopened = Agent::new(
        crate::backend::openrouter::OpenRouter::fixture(fixture.endpoint.clone()),
        crate::tools::Tools::new(project.path()).unwrap(),
    );
    reopened.enable_sessions(home.path()).unwrap();
    reopened.resume(&id).unwrap();
    assert!(!reopened.can_continue_goal());
    assert_eq!(
        reopened.goals().current().unwrap().status,
        crate::goal::Status::Paused
    );
    assert!(
        Value::Array(reopened.transport_messages())
            .encode()
            .contains("Keep every migration test green")
    );
    assert_eq!(fixture.finish().len(), 1);
}

fn is_compaction(event: &Value) -> bool {
    matches!(
        event.get("command").and_then(Value::as_str),
        Some("Context compaction")
    )
}
