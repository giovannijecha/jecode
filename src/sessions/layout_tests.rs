//! The flat session folder layout (`sessions/<id>/`): what each session owns,
//! when folders appear, and how sessions from different working directories stay
//! isolated in the shared `sessions/` root.

use super::*;
use crate::{effort::Effort, json::Value, redact::Redactor, test_support::Directory};
use std::fs;

fn message(role: &str, text: &str) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("content", Value::string(text)),
    ])
}

fn document(directory: &Directory) -> Document {
    let mut document = Document::new(
        directory.path().to_path_buf(),
        "fixture/model".into(),
        Effort::High,
    )
    .unwrap();
    document.messages = vec![
        message("system", "fixture system"),
        message("user", "First request"),
        message("assistant", "Answer"),
    ];
    document
}

fn store(home: &Directory, directory: &Directory) -> Store {
    Store::new(home.path().to_path_buf(), directory.path()).unwrap()
}

fn names(path: &std::path::Path) -> Vec<String> {
    let mut names = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn each_session_owns_one_flat_folder_created_only_when_used() {
    let home = Directory::new();
    let a = Directory::new();
    let b = Directory::new();
    let store_a = store(&home, &a);
    let store_b = store(&home, &b);
    let doc = document(&a);
    let sessions = home.path().join("sessions");
    let folder = store_a.session_directory(&doc.id);
    assert_eq!(store_a.sessions_dir(), sessions.as_path());
    assert_eq!(store_b.sessions_dir(), sessions.as_path());
    assert_eq!(folder, sessions.join(&doc.id));
    assert_eq!(
        store_a.attachments(&doc.id).directory(),
        folder.join("attachments")
    );
    assert_eq!(
        store_a.collaborator_home(&doc.id),
        folder.join("collaboration").join("child-home")
    );

    // Preparing an area and an output store creates nothing.
    let area = store_a.temporary_area(&doc.id).unwrap();
    let outputs = store_a.outputs(&doc.id, Redactor::empty()).unwrap();
    assert!(!sessions.exists());
    // Using them creates only their own folders, which no listing shows.
    area.ensure().unwrap();
    drop(outputs.create().unwrap());
    assert_eq!(names(&folder), ["outputs", "tmp"]);
    assert!(store_a.list().unwrap().sessions.is_empty());
    assert!(store_a.list().unwrap().warnings.is_empty());

    // The first save adds the journal, its lock and the summary cache.
    store_a.acquire(&doc.id).unwrap().save(&doc).unwrap();
    assert_eq!(
        names(&folder),
        [
            "outputs",
            "session.jsonl",
            "session.lock",
            "summary.json",
            "tmp"
        ]
    );
    assert_eq!(names(&sessions), [doc.id.as_str()]);
    let listing = store_a.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].id, doc.id);
    // Another working directory sees no session and no spurious warning.
    let other_listing = store_b.list().unwrap();
    assert!(other_listing.sessions.is_empty());
    assert!(other_listing.warnings.is_empty());
    assert!(store_b.load(&doc.id).is_err());
    assert!(store_b.delete(&doc.id).is_err());
}

#[test]
fn nested_journals_are_not_opened_or_rewritten_by_flat_session_operations() {
    let home = Directory::new();
    let project = Directory::new();
    let store = store(&home, &project);
    let old = document(&project);
    store.acquire(&old.id).unwrap().save(&old).unwrap();
    let bucket = store
        .sessions_dir()
        .join("0123456789abcdef0123456789abcdef");
    fs::create_dir(&bucket).unwrap();
    let nested = bucket.join(&old.id);
    fs::rename(store.session_directory(&old.id), &nested).unwrap();
    let journal = nested.join(layout::JOURNAL);
    let original = fs::read(&journal).unwrap();

    let current = document(&project);
    store.acquire(&current.id).unwrap().save(&current).unwrap();
    let listing = store.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].id, current.id);
    assert!(store.read(&old.id).is_err());
    assert!(store.delete(&old.id).is_err());
    store.delete(&current.id).unwrap();
    assert_eq!(fs::read(journal).unwrap(), original);
    assert!(!store.session_directory(&old.id).exists());
}

#[test]
fn sessions_from_different_projects_coexist_in_flat_root() {
    let home = Directory::new();
    let a = Directory::new();
    let b = Directory::new();
    let store_a = store(&home, &a);
    let store_b = store(&home, &b);
    let doc_a = document(&a);
    let doc_b = document(&b);
    store_a.acquire(&doc_a.id).unwrap().save(&doc_a).unwrap();
    store_b.acquire(&doc_b.id).unwrap().save(&doc_b).unwrap();

    // Remove summary caches to verify journal-header directory filtering too.
    let _ = fs::remove_file(store_a.summary_path(&doc_a.id));
    let _ = fs::remove_file(store_b.summary_path(&doc_b.id));

    let list_a = store_a.list_read_only().unwrap();
    assert_eq!(list_a.sessions.len(), 1);
    assert_eq!(list_a.sessions[0].id, doc_a.id);
    assert!(list_a.warnings.is_empty());

    let list_b = store_b.list_read_only().unwrap();
    assert_eq!(list_b.sessions.len(), 1);
    assert_eq!(list_b.sessions[0].id, doc_b.id);
    assert!(list_b.warnings.is_empty());

    // Deleting a session deletes its own attachments as a unit.
    let asset = store_a
        .attachments(&doc_a.id)
        .import_bytes("note.txt", b"hello")
        .unwrap();
    assert!(store_a.attachments(&doc_a.id).load(&asset.id).is_ok());
    store_a.delete(&doc_a.id).unwrap();
    assert!(store_a.attachments(&doc_a.id).load(&asset.id).is_err());
    assert!(store_b.read(&doc_b.id).is_ok());
}

#[test]
fn linked_sessions_root_and_linked_attachments_dir_are_rejected() {
    let home = Directory::new();
    let project = Directory::new();
    let outside = Directory::new();
    fs::write(outside.path().join("att-1-2-3.json"), "{}").unwrap();
    let store = store(&home, &project);
    let doc = document(&project);

    // A linked sessions/ root is rejected by list, acquire and load.
    crate::test_support::link_directory(outside.path(), store.sessions_dir());
    assert!(store.list().is_err());
    assert!(store.acquire(&doc.id).is_err());
    assert!(store.load(&doc.id).is_err());
    #[cfg(windows)]
    fs::remove_dir(store.sessions_dir()).unwrap();
    #[cfg(unix)]
    fs::remove_file(store.sessions_dir()).unwrap();

    // A linked session attachments/ folder is rejected on delete without touching outside files.
    store.acquire(&doc.id).unwrap().save(&doc).unwrap();
    let attachments = store.session_directory(&doc.id).join("attachments");
    crate::test_support::link_directory(outside.path(), &attachments);
    assert!(store.delete(&doc.id).is_err());
    assert!(outside.path().join("att-1-2-3.json").is_file());
    #[cfg(windows)]
    fs::remove_dir(&attachments).unwrap();
    #[cfg(unix)]
    fs::remove_file(&attachments).unwrap();
}

#[test]
fn replaced_directory_link_cannot_reassociate_an_earlier_session() {
    let home = Directory::new();
    let container = Directory::new();
    let dir_a = container.path().join("a");
    let dir_b = container.path().join("b");
    let moved_a = container.path().join("a-moved");
    fs::create_dir(&dir_a).unwrap();
    fs::create_dir(&dir_b).unwrap();
    let store_a = Store::new(home.path().to_path_buf(), &dir_a).unwrap();
    let doc_a = Document::new(dir_a.clone(), "fixture/model".into(), Effort::High).unwrap();
    store_a.acquire(&doc_a.id).unwrap().save(&doc_a).unwrap();

    // Rename A and replace it with a link to B: B must not adopt A's session.
    fs::rename(&dir_a, &moved_a).unwrap();
    crate::test_support::link_directory(&dir_b, &dir_a);
    let store_b = Store::new(home.path().to_path_buf(), &dir_b).unwrap();
    assert!(store_b.list().unwrap().sessions.is_empty());
    assert!(store_b.load(&doc_a.id).is_err());
    assert!(store_b.delete(&doc_a.id).is_err());
    #[cfg(windows)]
    fs::remove_dir(&dir_a).unwrap();
    #[cfg(unix)]
    fs::remove_file(&dir_a).unwrap();
}

#[test]
fn a_summary_alone_cannot_reassign_a_session_to_another_project() {
    let home = Directory::new();
    let project = Directory::new();
    let other = Directory::new();
    let owner = store(&home, &project);
    let foreign = store(&home, &other);
    let doc = document(&project);
    owner.acquire(&doc.id).unwrap().save(&doc).unwrap();
    let path = owner.summary_path(&doc.id);
    let mut cached = crate::json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    if let Value::Object(fields) = &mut cached {
        fields.insert(
            "working_directory".into(),
            Value::string(foreign.directory().to_string_lossy()),
        );
    }
    fs::write(&path, cached.encode()).unwrap();
    assert!(foreign.list_read_only().unwrap().sessions.is_empty());
    assert_eq!(owner.list_read_only().unwrap().sessions[0].id, doc.id);
}

#[test]
fn session_attachment_access_rejects_a_replaced_session_folder() {
    let home = Directory::new();
    let project = Directory::new();
    let other = Directory::new();
    let store = store(&home, &project);
    let doc = document(&project);
    let folder = store.session_directory(&doc.id);
    let pool = store.attachments(&doc.id);
    let asset = pool.import_bytes("draft.txt", b"draft").unwrap();
    let moved = other.path().join("moved");
    fs::rename(&folder, &moved).unwrap();
    crate::test_support::link_directory(&moved, &folder);
    assert!(pool.load(&asset.id).is_err());
    assert!(pool.import_bytes("other.txt", b"other").is_err());
    assert!(pool.remove_asset(&asset.id).is_err());
    #[cfg(windows)]
    fs::remove_dir(&folder).unwrap();
    #[cfg(unix)]
    fs::remove_file(&folder).unwrap();
    assert_eq!(names(&moved.join("attachments")).len(), 2);
}

#[test]
fn invalid_summary_cache_cannot_hide_a_valid_session() {
    let home = Directory::new();
    let project = Directory::new();
    let other = Directory::new();
    let store = store(&home, &project);
    let doc = document(&project);
    store.acquire(&doc.id).unwrap().save(&doc).unwrap();
    // Tamper summary.json with a different working_directory AND an invalid title
    // (control char); full validation must reject the cache and fall back to the journal.
    let summary_path = store.summary_path(&doc.id);
    let mut cached = crate::json::parse(&fs::read_to_string(&summary_path).unwrap()).unwrap();
    if let Value::Object(fields) = &mut cached {
        fields.insert(
            "working_directory".into(),
            Value::string(other.path().to_string_lossy()),
        );
        fields.insert("title".into(), Value::string("bad\ntitle"));
    }
    fs::write(&summary_path, cached.encode()).unwrap();
    let listed = store.list_read_only().unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].id, doc.id);
}

#[cfg(unix)]
#[test]
fn an_inaccessible_session_is_reported_without_hiding_other_conversations() {
    use std::os::unix::fs::PermissionsExt;

    let home = Directory::new();
    let directory = Directory::new();
    let store = store(&home, &directory);
    let inaccessible = document(&directory);
    let other = document(&directory);
    for doc in [&inaccessible, &other] {
        store.acquire(&doc.id).unwrap().save(doc).unwrap();
    }
    let folder = store.session_directory(&inaccessible.id);
    let journal = store.journal_path(&inaccessible.id);
    let original = fs::read(&journal).unwrap();
    let permissions = fs::metadata(&folder).unwrap().permissions();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    let denied = fs::symlink_metadata(&journal).is_err();
    let listing = store.list();
    fs::set_permissions(&folder, permissions).unwrap();
    if !denied {
        // A privileged test runner may bypass the fixture's permissions.
        return;
    }

    let listing = listing.unwrap();
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].id, other.id);
    assert!(
        listing
            .warnings
            .iter()
            .any(|warning| warning.starts_with(&format!("Session {}:", inaccessible.id))),
        "An inaccessible saved conversation must have a diagnostic: {:?}",
        listing.warnings
    );
    assert_eq!(fs::read(&journal).unwrap(), original);
}
