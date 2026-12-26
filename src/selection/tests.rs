use super::*;
use crate::test_support::Directory;

fn saved(directory: &Directory) -> (Store, Settings) {
    let store = Store::new(directory.path().to_path_buf());
    let mut settings =
        Settings::new("isolated-fixture-key".into(), "fixture/saved".into()).unwrap();
    settings.effort = Effort::High;
    store.save(&settings).unwrap();
    (store, settings)
}

#[test]
fn new_conversations_take_run_options_over_saved_defaults() {
    let directory = Directory::new();
    let (store, settings) = saved(&directory);
    let none = for_new(&settings, &store, &Selection::default()).unwrap();
    assert_eq!(
        (none.provider.as_str(), none.model.as_str(), none.effort),
        ("openrouter", "fixture/saved", Effort::High)
    );
    let model = for_new(
        &settings,
        &store,
        &Selection {
            model: Some("fixture/other".into()),
            ..Selection::default()
        },
    )
    .unwrap();
    assert_eq!(
        (model.model.as_str(), model.effort),
        ("fixture/other", Effort::Default)
    );
    let effort = for_new(
        &settings,
        &store,
        &Selection {
            effort: Some(Effort::Low),
            ..Selection::default()
        },
    )
    .unwrap();
    assert_eq!(
        (effort.model.as_str(), effort.effort),
        ("fixture/saved", Effort::Low)
    );
    // Another provider needs its own saved model or an explicit one.
    let error = for_new(
        &settings,
        &store,
        &Selection {
            provider: Some("openai-api".into()),
            ..Selection::default()
        },
    )
    .err()
    .unwrap();
    assert!(error.contains("--model"), "{error}");
}

#[test]
fn explicit_providers_report_their_own_missing_credentials() {
    let directory = Directory::new();
    let (_, settings) = saved(&directory);
    assert!(services(&settings, directory.path(), "openrouter").is_ok());
    let error = services(&settings, directory.path(), "openai-api")
        .err()
        .unwrap();
    assert!(error.contains("OpenAI API") && error.contains("providers login openai-api"));
    let error = services(&settings, directory.path(), "openai")
        .err()
        .unwrap();
    assert!(error.contains("ChatGPT") && error.contains("providers login openai"));
}

#[test]
fn explicit_provider_restores_history_when_saved_credentials_are_missing() {
    let directory = Directory::new();
    let fixture = crate::test_support::HttpFixture::new(vec![]);
    let mut agent = fixture_agent(&directory, &fixture.endpoint);
    let mut document = crate::sessions::Document::new(
        directory.path().to_path_buf(),
        "fixture/old".into(),
        Effort::Low,
    )
    .unwrap();
    document.backend = "openai-api".into();
    document.mode = Some(crate::mode::Mode::Inspect);
    document.messages = agent.sessions().unwrap().snapshot().messages;
    document.messages.push(crate::json::Value::object([
        ("role", crate::json::Value::string("user")),
        ("content", crate::json::Value::string("Keep this history")),
    ]));
    let id = document.id.clone();
    let saved = crate::sessions::Handle::new(
        agent.sessions().unwrap().store(),
        document,
        agent.redactor(),
    );
    saved.flush().unwrap();
    drop(saved);
    let journal = agent.sessions().unwrap().store().fixture_journal(&id);
    let saved_bytes = std::fs::read(&journal).unwrap();
    let error = agent.resume(&id).unwrap_err();
    assert!(
        error.contains("openai-api has no configured account"),
        "{error}"
    );
    assert_eq!(std::fs::read(&journal).unwrap(), saved_bytes);
    let home = directory.path().join(".jecode");
    let store = Store::new(home);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/new".into()).unwrap();
    store.save(&settings).unwrap();
    let original = std::fs::read(store.path()).unwrap();
    let before = agent.sessions().unwrap().id();
    let incompatible = resume(
        &mut agent,
        &id,
        &Selection {
            provider: Some("openai-api".into()),
            model: Some("fixture/new".into()),
            ..Selection::default()
        },
        &settings,
        &store,
    )
    .unwrap_err();
    assert!(incompatible.contains("OpenAI API"), "{incompatible}");
    assert_eq!(std::fs::read(&journal).unwrap(), saved_bytes);
    assert_eq!(agent.sessions().unwrap().id(), before);
    assert_eq!(
        agent.sessions().unwrap().store().read(&id).unwrap().backend,
        "openai-api"
    );
    let status = resume(
        &mut agent,
        &id,
        &Selection {
            provider: Some("openrouter".into()),
            model: Some("fixture/new".into()),
            ..Selection::default()
        },
        &settings,
        &store,
    )
    .unwrap();
    assert!(status.contains("fixture/new"));
    assert_eq!(agent.backend_id(), "openrouter");
    assert_eq!(agent.model(), "fixture/new");
    assert_eq!(agent.modes().current(), crate::mode::Mode::Inspect);
    let restored = agent.sessions().unwrap().snapshot();
    assert_eq!(restored.compatible_from, restored.messages.len());
    assert!(restored.messages.iter().any(|message| {
        message.get("content").and_then(crate::json::Value::as_str) == Some("Keep this history")
    }));
    assert_eq!(std::fs::read(store.path()).unwrap(), original);
    assert_eq!(fixture.finish().len(), 0);
}

#[test]
fn invalid_resume_overrides_leave_the_current_session_and_target_journal_intact() {
    let directory = Directory::new();
    let fixture = crate::test_support::HttpFixture::new(vec![(
        200,
        crate::test_support::completion("Saved answer.", vec![]),
    )]);
    let mut agent = fixture_agent(&directory, &fixture.endpoint);
    agent
        .run_turn("Keep this history", &mut |_| Ok(()))
        .unwrap();
    let saved = agent.sessions().unwrap();
    let id = saved.id();
    let journal = saved.store().fixture_journal(&id);
    drop(saved);
    agent
        .start_new("fixture/current".into(), Effort::Low)
        .unwrap();
    let current_id = agent.sessions().unwrap().id();
    let home = directory.path().join(".jecode");
    let store = Store::new(home);
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/default".into()).unwrap();
    // Rejection must not even repair an interrupted write on the target.
    let mut saved_bytes = std::fs::read(&journal).unwrap();
    saved_bytes.extend_from_slice(b"{\"partial\":");
    std::fs::write(&journal, &saved_bytes).unwrap();

    let error = resume(
        &mut agent,
        &id,
        &Selection {
            provider: Some("openai-api".into()),
            model: Some("fixture/new".into()),
            ..Selection::default()
        },
        &settings,
        &store,
    )
    .unwrap_err();
    assert!(error.contains("OpenAI API"), "{error}");
    assert_eq!(agent.sessions().unwrap().id(), current_id);
    assert_eq!(agent.model(), "fixture/current");
    assert_eq!(agent.modes().current(), crate::mode::Mode::Full);
    assert_eq!(std::fs::read(&journal).unwrap(), saved_bytes);

    let status = resume(&mut agent, &id, &Selection::default(), &settings, &store).unwrap();
    assert!(
        status.contains("Recovered the last valid checkpoint in Inspect"),
        "{status}"
    );
    assert_eq!(agent.sessions().unwrap().id(), id);
    assert_eq!(agent.modes().current(), crate::mode::Mode::Inspect);
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn resume_commits_collaborator_recovery_together_with_the_overrides() {
    use crate::{json::Value, mode::Mode, sessions::Handle};

    let directory = Directory::new();
    let fixture = crate::test_support::HttpFixture::new(vec![]);
    let mut agent = fixture_agent(&directory, &fixture.endpoint);
    let (store, settings) = saved(&directory);
    let sessions = agent.sessions().unwrap().store();
    let mut document = Document::new(
        directory.path().to_path_buf(),
        "fixture/old".into(),
        Effort::Default,
    )
    .unwrap();
    document.mode = Some(Mode::Inspect);
    document.messages = agent.sessions().unwrap().snapshot().messages;
    document.events.push(Value::object([
        ("type", Value::string("collaboration")),
        ("kind", Value::string("created")),
        ("sequence", Value::number(1)),
        ("after_message", Value::number(document.messages.len())),
        (
            "records",
            Value::Array(vec![Value::object([
                ("id", Value::string("a1")),
                ("number", Value::number(1)),
                ("state", Value::string("running")),
                ("log", Value::Array(vec![])),
            ])]),
        ),
    ]));
    let id = document.id.clone();
    let handle = Handle::new(sessions.clone(), document, agent.redactor());
    handle.flush().unwrap();
    drop(handle);
    let path = sessions.fixture_journal(&id);
    let before = std::fs::read_to_string(&path).unwrap();

    resume(
        &mut agent,
        &id,
        &Selection {
            model: Some("fixture/override".into()),
            mode: Some(Mode::Full),
            ..Selection::default()
        },
        &settings,
        &store,
    )
    .unwrap();
    let after = std::fs::read_to_string(path).unwrap();
    assert!(after.starts_with(&before));
    assert_eq!(after[before.len()..].lines().count(), 1);
    let saved = sessions.read(&id).unwrap();
    assert_eq!(saved.model.as_deref(), Some("fixture/override"));
    assert_eq!(saved.current_mode(), Mode::Full);
    assert_eq!(
        saved
            .events
            .iter()
            .filter(|event| event.get("kind").and_then(Value::as_str) == Some("unknown"))
            .count(),
        1
    );
    assert_eq!(
        agent.collaboration().snapshot()[0]
            .get("state")
            .and_then(Value::as_str),
        Some("unknown")
    );
    assert_eq!(fixture.finish().len(), 0);
}

#[test]
fn provider_only_resume_of_an_unselected_session_requires_a_real_model() {
    use crate::{backend::unconfigured, sessions::Handle, tools::Tools};

    let directory = Directory::new();
    let home = directory.path().join(".jecode");
    let store = Store::new(home.clone());
    let settings = Settings::unconfigured();
    let fixture = crate::test_support::HttpFixture::new(vec![]);
    let services =
        crate::backend::openrouter::OpenRouter::fixture(fixture.endpoint.clone()).services();
    let client = unconfigured::client("openrouter", None, None, "Choose a model".into());
    let mut agent = Agent::with_backend(client, Tools::new(directory.path()).unwrap());
    agent.register_backend(services);
    agent.enable_sessions(&home).unwrap();
    let mut document = Document::new(
        directory.path().to_path_buf(),
        String::new(),
        Effort::Default,
    )
    .unwrap();
    document.messages = agent.sessions().unwrap().snapshot().messages;
    let attachment = directory.path().join("draft.txt");
    std::fs::write(&attachment, "Saved draft without a model").unwrap();
    document.input.staged = agent.import_attachments(&[attachment]).unwrap();
    let id = document.id.clone();
    let handle = Handle::new(
        agent.sessions().unwrap().store(),
        document,
        agent.redactor(),
    );
    handle.flush().unwrap();
    drop(handle);

    let mut selection = Selection {
        provider: Some("openrouter".into()),
        ..Selection::default()
    };
    let error = resume(&mut agent, &id, &selection, &settings, &store).unwrap_err();
    assert!(error.contains("choose one with --model ID"), "{error}");
    assert!(!agent.has_model());

    selection.model = Some("fixture/selected".into());
    let status = resume(&mut agent, &id, &selection, &settings, &store).unwrap();
    assert!(status.contains("fixture/selected"), "{status}");
    assert!(agent.has_model());
    assert!(!agent.needs_configuration());
    assert_eq!(agent.model(), "fixture/selected");
    assert_eq!(fixture.finish().len(), 0);
}

#[test]
fn the_most_recent_session_is_found_without_opening_it() {
    let directory = Directory::new();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    assert!(
        last_session(directory.path(), &project)
            .unwrap_err()
            .contains("No saved conversations")
    );
}

fn fixture_agent(directory: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::new(
        crate::backend::openrouter::OpenRouter::fixture(endpoint.into()),
        crate::tools::Tools::new(directory.path()).unwrap(),
    );
    agent
        .enable_sessions(&directory.path().join(".jecode"))
        .unwrap();
    agent
}

#[test]
fn resumed_conversations_keep_their_selection_unless_a_run_option_names_it() {
    let directory = Directory::new();
    let fixture = crate::test_support::HttpFixture::new(vec![(
        200,
        crate::test_support::completion("Saved answer.", vec![]),
    )]);
    let home = directory.path().join(".jecode");
    let store = Store::new(home.clone());
    let settings = Settings::new("isolated-fixture-key".into(), "fixture/default".into()).unwrap();
    store.save(&settings).unwrap();
    let saved_config = std::fs::read(store.path()).unwrap();

    let mut first = fixture_agent(&directory, &fixture.endpoint);
    first.set_model("fixture/saved".into()).unwrap();
    first.set_effort(Effort::Low);
    first.modes().set(crate::mode::Mode::Inspect).unwrap();
    first
        .run_turn(
            crate::attachments::Prompt::plain("remember this"),
            &mut |_event: crate::events::Event| Ok(()),
        )
        .unwrap();
    let handle = first.sessions().unwrap();
    first.save_session().unwrap();
    let id = handle.id();
    drop(handle);
    drop(first);
    assert_eq!(last_session(&home, directory.path()).unwrap(), id);

    // No run option: the saved conversation's own choices return.
    let mut resumed = fixture_agent(&directory, &fixture.endpoint);
    let status = resume(&mut resumed, &id, &Selection::default(), &settings, &store).unwrap();
    assert_eq!(status, "Ready for a new request.");
    assert_eq!(
        (resumed.model(), resumed.effort(), resumed.modes().current(),),
        ("fixture/saved", Effort::Low, crate::mode::Mode::Inspect,)
    );
    drop(resumed);

    // Named options change this conversation only.
    let mut resumed = fixture_agent(&directory, &fixture.endpoint);
    let summary = resume(
        &mut resumed,
        &id,
        &Selection {
            model: Some("fixture/override".into()),
            mode: Some(crate::mode::Mode::Full),
            ..Selection::default()
        },
        &settings,
        &store,
    )
    .unwrap();
    assert!(
        summary.contains("fixture/override") && summary.contains("Mode set to Full · was Inspect")
    );
    assert_eq!(
        (resumed.model(), resumed.effort(), resumed.modes().current()),
        ("fixture/override", Effort::Default, crate::mode::Mode::Full)
    );
    resumed.save_session().unwrap();
    let document = resumed.sessions().unwrap().snapshot();
    assert_eq!(document.model.as_deref(), Some("fixture/override"));
    assert_eq!(document.current_mode(), crate::mode::Mode::Full);
    assert_eq!(std::fs::read(store.path()).unwrap(), saved_config);
    assert_eq!(fixture.finish().len(), 1);
}
