use super::*;
use crate::{
    effort::Effort,
    json::{self, Value},
    test_support::Directory,
};
use std::fs;

#[test]
fn current_journals_ignore_saved_routing_and_omit_it_from_new_checkpoints() {
    let directory = Directory::new();
    let home = Directory::new();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let mut saved = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::High,
    )
    .unwrap();
    saved.messages = ["system", "user", "assistant"]
        .map(|role| {
            Value::object([
                ("role", Value::string(role)),
                ("content", Value::string(role)),
            ])
        })
        .into();
    store.create(&saved.id).unwrap().save(&saved).unwrap();
    let path = store.journal_path(&saved.id);
    let first = fs::read_to_string(&path).unwrap();
    let mut checkpoint = json::parse(first.trim_end()).unwrap();
    assert!(checkpoint.get("state").unwrap().get("routing").is_none());
    for routing in [
        json::parse(r#"{"mode":"endpoint","endpoint":"fixture/fp8"}"#).unwrap(),
        Value::Bool(false),
    ] {
        let Value::Object(fields) = &mut checkpoint else {
            unreachable!()
        };
        let Some(Value::Object(state)) = fields.get_mut("state") else {
            unreachable!()
        };
        state.insert("routing".into(), routing);
        let original = format!("{}\n", checkpoint.encode());
        fs::write(&path, &original).unwrap();

        let (mut resumed, damaged) = store.load(&saved.id).unwrap();
        assert!(!damaged);
        assert_eq!(resumed.value(), saved.value());
        resumed.effort = Effort::Default;
        store.acquire(&saved.id).unwrap().save(&resumed).unwrap();
        let journal = fs::read_to_string(&path).unwrap();
        let appended = journal.strip_prefix(&original).unwrap();
        let next = json::parse(appended.trim_end()).unwrap();
        assert!(next.get("state").unwrap().get("routing").is_none());
        assert_eq!(store.load(&saved.id).unwrap().0.effort, Effort::Default);
    }
}
