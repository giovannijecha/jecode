use super::*;
use crate::{effort::Effort, json::Value, sessions::Document, test_support::Directory};

fn save(store: &Store, id: &str) {
    let mut doc = Document::new(
        store.directory().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.id = id.into();
    doc.messages = vec![
        Value::object([
            ("role", Value::string("system")),
            ("content", Value::string("Test")),
        ]),
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Explore\n  the project")),
        ]),
    ];
    doc.title = Some("Previous title".into());
    store.create(id).unwrap().save(&doc).unwrap();
}

#[test]
fn codes_are_local_and_independent_of_cached_metadata() {
    let project = Directory::new();
    let home = Directory::new();
    let other = Directory::new();
    let store = Store::new(home.path().to_path_buf(), project.path()).unwrap();
    let id = "1793721600123-4812-0";
    save(&store, id);
    let path = store.journal_path(id);
    let before = std::fs::read(&path).unwrap();
    let summary = store.list().unwrap().sessions.remove(0);
    assert_eq!(summary.label(), "#GJG3XS");
    assert_eq!(summary.preview, "Explore the project");
    assert_eq!(summary.title, "Previous title");
    assert_eq!(summary.prompts, 1);
    assert_eq!(store.code_for(id), summary.code);
    assert_eq!(store.resolve("#gjg3xs").unwrap(), id);
    assert_eq!(store.resolve(id).unwrap(), id);
    std::fs::remove_file(store.summary_path(id)).unwrap();
    assert_eq!(store.resolve("GJG3XS").unwrap(), id);
    assert_eq!(
        store.list_read_only().unwrap().sessions[0].code,
        summary.code
    );
    assert!(!store.summary_path(id).exists());
    assert_eq!(std::fs::read(path).unwrap(), before);
    let sibling = Store::new(home.path().to_path_buf(), other.path()).unwrap();
    assert!(sibling.resolve("GJG3XS").is_err());
    for input in [
        "GJG3X",
        "##GJG3XS",
        "../GJG3XS",
        "#123456",
        "#GJG3XS!",
        "GJG3XS1",
        "GJG3XS9NTN6H2",
    ] {
        assert!(store.resolve(input).is_err(), "{input}");
    }
}

#[test]
fn a_collision_extends_both_codes_and_never_resumes_the_first_match() {
    let project = Directory::new();
    let home = Directory::new();
    let store = Store::new(home.path().to_path_buf(), project.path()).unwrap();
    let a = "1793721600123-4812-6335";
    let b = "1793721600123-4812-32173";
    save(&store, a);
    assert_eq!(store.code_for(a), "EFQ5DY");
    save(&store, b);
    assert!(store.resolve("EFQ5DY").unwrap_err().contains("Ambiguous"));
    let listing = store.list_read_only().unwrap();
    assert_eq!(listing.sessions.len(), 2);
    for entry in listing.sessions {
        assert_eq!(
            entry.code,
            if entry.id == a { "EFQ5DY8" } else { "EFQ5DY9" }
        );
        assert_eq!(store.resolve(&entry.label()).unwrap(), entry.id);
        assert_eq!(entry.code, store.code_for(&entry.id));
    }
    // Even an unreadable journal must keep a colliding code ambiguous.
    std::fs::write(store.journal_path(a), "broken\n").unwrap();
    assert!(store.resolve("efq5dy").unwrap_err().contains("Ambiguous"));
    assert_eq!(store.resolve("EFQ5DY9").unwrap(), b);

    // Adding an unsaved conversation must not shorten the surviving code.
    let mut pending = store.read(b).unwrap();
    pending.id = "1793721600123-4812-99".into();
    let handle =
        crate::sessions::Handle::new(store.clone(), pending, crate::redact::Redactor::empty());
    let menu = handle.list_sessions().unwrap();
    assert_eq!(menu.sessions.len(), 2);
    assert_eq!(menu.sessions[0].id, handle.id());
    assert_eq!(menu.sessions[1].code, "EFQ5DY9");
    assert_eq!(store.resolve(&menu.sessions[1].code).unwrap(), b);
}

#[test]
fn creation_time_handles_leap_days_and_centuries() {
    assert_eq!(date_time(0), "1970-01-01 00:00 UTC");
    assert_eq!(date_time(951782400000), "2000-02-29 00:00 UTC");
    assert_eq!(date_time(4107542399999), "2100-02-28 23:59 UTC");
    assert_eq!(date_time(4107542400000), "2100-03-01 00:00 UTC");
    assert_eq!(date_time(146097 * 86400000), "2370-01-01 00:00 UTC");
}
