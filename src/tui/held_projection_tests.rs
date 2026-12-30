use super::*;
use crate::{
    backend::{Model, openrouter::OpenRouter},
    effort::Effort,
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
    let menu = app.models_menu();
    assert!(matches!(
        menu.options[1].badge,
        Some(selector::Badge::Current)
    ));
    assert!(menu.options[0].badge.is_none());
    assert!(fixture.finish().is_empty());
}
