use super::*;
use crate::sessions::{Document, layout};
use crate::{
    effort::Effort,
    json::Value,
    test_support::{Directory, link_directory},
};

fn save(store: &Store, id: &str, data: &[u8]) -> PathBuf {
    let mut doc = Document::new(
        store.directory().to_owned(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    doc.id = id.into();
    doc.messages.push(Value::object([
        ("role", Value::string("system")),
        ("content", Value::string("fixture")),
    ]));
    store.acquire(id).unwrap().save(&doc).unwrap();
    let (_, file) = store
        .temporary_area(id)
        .unwrap()
        .file("build/log.txt", true)
        .unwrap();
    fs::write(&file, data).unwrap();
    file
}

#[test]
fn inventory_counts_each_area_once_and_cleanup_keeps_siblings_and_persistent_files() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let main = save(&store, "1", b"main");
    let other = save(&store, "2", b"another");
    let former_project = Directory::new();
    let child = Store::new(store.collaborator_home("1"), former_project.path()).unwrap();
    let log = save(&child, "3", b"child");
    drop(former_project);
    let shared = Store::new(store.collaborator_home("1"), project.path()).unwrap();
    let sibling = save(&shared, "4", b"shared");
    let output = store
        .session_directory("1")
        .join(layout::OUTPUTS)
        .join("stdout");
    let attachment = store.bucket().join(layout::ATTACHMENTS).join("attachment");
    let historical = store.collaboration("1").join("a1/tree/tmp/build/log.txt");
    for path in [&output, &attachment, &historical] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"persistent").unwrap();
    }
    let kept = [
        store.fixture_journal("1"),
        child.fixture_journal("3"),
        store.summary_path("1"),
        child.summary_path("3"),
        output,
        attachment,
        historical,
        other,
        sibling,
    ];
    let before = kept.each_ref().map(|path| fs::read(path).unwrap());
    let inventory = store.temporary_inventory().unwrap();
    assert!(inventory.warnings.is_empty(), "{:?}", inventory.warnings);
    let sizes: Vec<_> = inventory
        .areas
        .iter()
        .map(|(target, info)| (target.as_str(), info.bytes))
        .collect();
    assert_eq!(sizes, [("2", 7), ("1/4", 6), ("1/3", 5), ("1", 4)]);

    let preview = store.prepare_temporary("1", None, false).unwrap();
    assert_eq!(preview.contents().unwrap(), (1, 1, 4));
    assert_eq!(
        preview.references().collect::<Vec<_>>(),
        ["tmp:build/log.txt"]
    );
    assert!(preview.clean().is_err());
    assert!(main.exists());
    store
        .prepare_temporary("1", None, true)
        .unwrap()
        .clean()
        .unwrap();
    assert!(!main.exists());
    assert!(log.exists());
    store
        .prepare_temporary("1", Some("3"), true)
        .unwrap()
        .clean()
        .unwrap();
    assert!(!log.exists());
    assert_eq!(kept.each_ref().map(|path| fs::read(path).unwrap()), before);
    assert_eq!(
        store
            .prepare_temporary("1", None, false)
            .unwrap()
            .contents()
            .unwrap(),
        (0, 0, 0)
    );
}

#[test]
fn writer_locks_exclude_cleanup_in_both_directions_through_confirmation() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let main = save(&store, "1", b"main");
    let child = Store::new(store.collaborator_home("1"), project.path()).unwrap();
    let log = save(&child, "2", b"child");
    let parent_writer = store.acquire("1").unwrap();
    assert!(store.prepare_temporary("1", None, true).is_err());
    assert!(store.prepare_temporary("1", Some("2"), true).is_err());
    assert_eq!(store.temporary_inventory().unwrap().areas.len(), 2);
    drop(parent_writer);
    let writer = child.acquire("2").unwrap();
    assert!(store.prepare_temporary("1", Some("2"), true).is_err());
    drop(writer);
    let pending = store.prepare_temporary("1", Some("2"), true).unwrap();
    assert!(store.acquire("1").is_err());
    assert!(child.acquire("2").is_err());
    drop(pending);
    assert!(store.acquire("1").is_ok());
    assert!(child.acquire("2").is_ok());
    assert!(main.exists() && log.exists());
}

#[test]
fn refuses_links_in_the_area_or_its_ancestry_and_never_touches_the_target() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let file = save(&store, "1", b"kept");
    let outside = project.path().join("outside");
    fs::write(&outside, b"untouched").unwrap();
    link_directory(project.path(), &file.with_file_name("link"));
    let inventory = store.temporary_inventory().unwrap();
    assert_eq!(inventory.areas[0].1.skipped, 1);
    assert_eq!(inventory.areas[0].1.bytes, 4);
    assert!(store.prepare_temporary("1", None, true).is_err());
    assert!(file.exists());
    let session = store.session_directory("1");
    let moved = store.bucket().join("moved");
    fs::rename(&session, &moved).unwrap();
    link_directory(&moved, &session);
    assert!(store.temporary_inventory().unwrap().areas.is_empty());
    assert!(store.prepare_temporary("1", None, true).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"untouched");
    assert!(moved.join("tmp/build/log.txt").exists());
}

#[test]
fn unknown_foreign_or_unsupported_sessions_are_not_adopted() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    assert!(store.temporary_inventory().unwrap().areas.is_empty());
    assert!(store.prepare_temporary("1", None, true).is_err());
    assert!(!store.bucket().exists());
    let file = save(&store, "1", b"keep");
    let other = save(&store, "2", b"other");
    let marker = |id| {
        store
            .session_directory(id)
            .join(layout::TEMPORARY)
            .join(".jecode-tmp.json")
    };
    fs::copy(marker("2"), marker("1")).unwrap();
    fs::write(store.fixture_journal("2"), b"{}\n").unwrap();
    assert!(store.prepare_temporary("1", None, true).is_err());
    assert!(store.prepare_temporary("2", None, true).is_err());
    assert!(file.exists() && other.exists());
}
