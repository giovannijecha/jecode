use super::*;

#[test]
fn provider_choice_marks_conversation_and_saved_default_separately() {
    let services = [
        crate::backend::Services::fixture("http://127.0.0.1:1"),
        crate::backend::Services::from_service(crate::backend::openai::Api::fixture(
            crate::auth::openai::Session::fixture("fixture-token"),
            "http://127.0.0.1:1",
        )),
    ];
    let menu = Selector::providers(&services, "openrouter", "openai");
    assert_eq!(menu.options[0].badge, Some(Badge::Current));
    assert_eq!(menu.options[1].badge, Some(Badge::Default));
    assert!(matches!(menu.options[1].choice, Choice::Provider("openai")));
}

#[test]
fn model_search_matches_friendly_names_and_keeps_selection_in_the_filtered_list() {
    let models: Vec<_> = (0..12)
        .map(|index| Model {
            id: format!("provider/model-{index}"),
            name: format!("Friendly Model {index}"),
            prompt_price: None,
            completion_price: None,
            efforts: vec![Effort::Default],
        })
        .collect();
    let mut menu = Selector::models(&models, "provider/model-0");
    assert!(menu.searchable);
    for _ in 0..11 {
        menu.move_selection(false);
    }
    assert!(matches!(menu.chosen(), Some(Choice::Model(11))));
    menu.editor.insert("Friendly Model 9");
    menu.refresh();
    assert_eq!(menu.filtered.len(), 1);
    assert!(menu.options.iter().all(|row| row.fact.is_empty()));
    assert!(matches!(menu.chosen(), Some(Choice::Model(9))));
    menu.editor.replace("no-such-model".into());
    menu.refresh();
    assert!(menu.chosen().is_none());
}

#[test]
fn a_pasted_session_id_outweighs_a_request_quoting_it() {
    let target = "1793721600123-4812-6335";
    let sessions = ["1793721600123-4812-63350", target].map(|id| crate::sessions::Summary {
        id: id.into(),
        code: if id == target { "K7M2AX" } else { "K7M2AY" }.into(),
        created: 0,
        prompts: 1,
        preview: format!("{target} was mentioned"),
        title: String::new(),
        updated: 0,
        backend: "openrouter".into(),
        model: "provider/model".into(),
    });
    let mut menu = Selector::sessions(&sessions, "");
    menu.editor.replace(target.into());
    menu.refresh();
    assert!(matches!(menu.chosen(), Some(Choice::Session(1))));
}

#[test]
fn search_matches_session_identity_and_history() {
    let now = crate::sessions::now();
    let sessions: Vec<_> = (0..10)
        .map(|index| crate::sessions::Summary {
            id: format!("session-{index}"),
            code: format!("K7M2A{index}"),
            created: now,
            prompts: 1,
            preview: format!("Request {index}"),
            title: format!("Legacy {index}"),
            updated: now,
            backend: "openrouter".into(),
            model: "provider/model".into(),
        })
        .collect();
    let mut menu = Selector::sessions(&sessions, "session-0");
    assert!(menu.searchable);
    assert_eq!(menu.options[8].name, "#K7M2A8");
    assert_eq!(menu.options[8].fact, "Request 8");
    for query in ["session-8", "k7m2a8", "#K7M2A8", "request 8", "legacy 8"] {
        menu.editor.replace(query.into());
        menu.refresh();
        assert_eq!(menu.filtered.len(), 1, "{query}");
        assert!(matches!(menu.chosen(), Some(Choice::Session(8))));
    }
    for query in [
        "openrouter",
        "provider/model",
        "openrouter/provider/model",
        "just now",
    ] {
        menu.editor.replace(query.into());
        menu.refresh();
        assert_eq!(menu.filtered.len(), 10);
    }
}
