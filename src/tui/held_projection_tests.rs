use super::*;
use crate::{
    backend::{Model, openrouter::OpenRouter},
    effort::Effort,
    json::Value,
    test_support::{Directory, HttpFixture},
    tools::Tools,
};

fn app(directory: &Directory, fixture: &HttpFixture) -> App {
    App::new(
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(directory.path()).unwrap(),
        ),
        super::tests::config(directory),
        None,
    )
}

#[test]
fn held_model_and_effort_preview_the_choices_applied_after_the_turn() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let agent = app.hold();

    app.defer(held::Deferred::Model {
        model: "fixture/other".into(),
        effort: Effort::High,
        services: None,
    });
    assert_eq!(app.facts().model, "fixture/other");
    assert_eq!(app.facts().effort, Effort::High);
    app.defer(held::Deferred::Model {
        model: "fixture/other".into(),
        effort: Effort::Low,
        services: None,
    });
    assert_eq!(app.facts().effort, Effort::Low);
    assert_eq!(agent.model(), "fixture/model");
    assert_eq!(agent.effort(), Effort::Default);
    app.agent = Some(agent);
    app.apply_deferred();
    let agent = app.agent.as_ref().unwrap();
    assert_eq!(agent.model(), "fixture/other");
    assert_eq!(agent.effort(), Effort::Low);
    assert!(fixture.finish().is_empty());
}

#[test]
fn validated_key_is_used_by_later_menus_while_the_agent_is_held() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, Value::object([("data", Value::Array(vec![]))]))]);
    let mut app = app(&directory, &fixture);
    let _agent = app.hold();
    let services = app
        .facts()
        .services
        .with_credential("replacement-fixture-key".into())
        .unwrap();
    app.finish_key("replacement-fixture-key".into(), Ok(services))
        .unwrap();
    app.open_model_providers(false);
    super::tests::wait_until(&mut app, |app| app.job.is_none());
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .headers
            .iter()
            .any(|header| header == "Authorization: Bearer replacement-fixture-key")
    );
}

#[test]
fn model_menu_marks_the_held_choice_as_current() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![]);
    let mut app = app(&directory, &fixture);
    let _agent = app.hold();
    app.defer(held::Deferred::Model {
        model: "fixture/other".into(),
        effort: Effort::Default,
        services: None,
    });
    app.catalog = ["fixture/model", "fixture/other"]
        .into_iter()
        .map(|id| Model {
            id: id.into(),
            name: id.into(),
            prompt_price: None,
            completion_price: None,
            efforts: vec![Effort::Default],
        })
        .collect();
    let menu = app.models_menu(false);
    assert!(matches!(
        menu.options[1].badge,
        Some(selector::Badge::Current)
    ));
    assert!(menu.options[0].badge.is_none());
    assert!(fixture.finish().is_empty());
}
