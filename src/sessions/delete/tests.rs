use super::*;
use crate::{effort::Effort, test_support::Directory};

#[test]
fn deleting_parent_retains_collaborator_evidence_and_historical_files() {
    let (_home, _project, store, mut document) = fixture();
    let retained = store.collaboration(&document.id);
    let copy = retained.join("a1/tree");
    fs::create_dir_all(&copy).unwrap();
    let draft = copy.join("draft.txt");
    fs::write(&draft, b"unpublished edits").unwrap();
    let previous = retained.join("parent-0.json");
    fs::write(&previous, b"previous record").unwrap();
    let record = Value::object([
        ("id", Value::string("a1")),
        ("number", Value::number(1)),
        ("title", Value::string("Inspect")),
        ("state", Value::string("returned")),
        ("child_session", Value::string("4-5-6")),
        (
            "directory",
            Value::string(document.directory.to_string_lossy()),
        ),
        ("closed", Value::Bool(true)),
        ("files", Value::Array(vec![Value::string("source.txt")])),
        (
            "reported_files",
            Value::Array(vec![Value::string("notes.txt")]),
        ),
        ("checks", Value::Array(vec![Value::string("check")])),
        ("sent_version", Value::number(1)),
        ("received_version", Value::number(1)),
        (
            "log",
            Value::Array(vec![
                Value::object([
                    ("kind", Value::string("assignment")),
                    ("version", Value::number(1)),
                    ("instructions", Value::string("")),
                ]),
                Value::object([
                    ("kind", Value::string("returned")),
                    ("version", Value::number(1)),
                ]),
            ]),
        ),
        (
            "report",
            Value::object([
                ("version", Value::number(1)),
                ("text", Value::string("Completed report")),
            ]),
        ),
    ]);
    document.events.push(Value::object([
        ("type", Value::string("collaboration")),
        ("sequence", Value::number(1)),
        ("kind", Value::string("closed")),
        ("records", Value::Array(vec![record.clone()])),
        ("after_message", Value::number(document.messages.len())),
    ]));
    let journal = store.journal_path(&document.id);
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);

    let report = store.delete(&document.id).unwrap();
    assert_eq!(
        report.retained_collaboration.as_deref(),
        Some(retained.as_path())
    );
    assert!(!journal.exists());
    assert_eq!(fs::read(&draft).unwrap(), b"unpublished edits");
    // The retained subtree stays in the session folder beside the inert lock,
    // and the deleted parent is neither listed nor resumable.
    let mut left = fs::read_dir(store.session_directory(&document.id))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    left.sort();
    assert_eq!(left, ["collaboration", "session.lock"]);
    assert!(store.list().unwrap().sessions.is_empty());
    assert!(store.list().unwrap().warnings.is_empty());
    assert!(store.read(&document.id).is_err());
    assert!(store.delete(&document.id).is_err());
    assert_eq!(fs::read(&draft).unwrap(), b"unpublished edits");
    assert_eq!(fs::read(&previous).unwrap(), b"previous record");
    let manifest =
        crate::json::parse(&fs::read_to_string(retained.join("parent-1.json")).unwrap()).unwrap();
    assert_eq!(
        manifest.get("parent_session_id").and_then(Value::as_str),
        Some(document.id.as_str())
    );
    assert_eq!(
        manifest.get("working_directory").and_then(Value::as_str),
        Some(document.directory.to_str().unwrap())
    );
    let saved = &manifest.get("records").and_then(Value::as_array).unwrap()[0];
    for field in [
        "closed",
        "child_session",
        "directory",
        "files",
        "reported_files",
        "checks",
    ] {
        assert_eq!(saved.get(field), record.get(field), "{field}");
    }
    for field in ["workspace", "workspace_info", "workspace_closed"] {
        assert!(saved.get(field).is_none(), "{field}");
    }
    assert_eq!(
        saved.get("received_version").and_then(Value::as_usize),
        Some(1)
    );
    assert_eq!(
        saved
            .get("report")
            .and_then(|report| report.get("text"))
            .and_then(Value::as_str),
        Some("Completed report")
    );
}

#[test]
fn conflicting_retained_record_keeps_parent_journal_intact() {
    let (_home, _project, store, document) = fixture();
    let retained = store.collaboration(&document.id);
    fs::create_dir_all(&retained).unwrap();
    fs::write(retained.join("child.txt"), "owned child data").unwrap();
    fs::write(retained.join("parent-0.json"), "foreign record").unwrap();
    let journal = store.journal_path(&document.id);
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let before = fs::read(&journal).unwrap();

    let error = store.delete(&document.id).unwrap_err();
    assert!(error.contains("Retained collaborator record changed"));
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert_eq!(
        fs::read_to_string(retained.join("child.txt")).unwrap(),
        "owned child data"
    );
}

fn fixture() -> (Directory, Directory, Store, Document) {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_path_buf(), project.path()).unwrap();
    let document = Document::new(
        project.path().to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap();
    let mut document = document;
    document.messages = vec![
        crate::json::Value::object([
            ("role", crate::json::Value::string("system")),
            ("content", crate::json::Value::string("fixture")),
        ]),
        crate::json::Value::object([
            ("role", crate::json::Value::string("user")),
            ("content", crate::json::Value::string("hello")),
        ]),
        crate::json::Value::object([
            ("role", crate::json::Value::string("assistant")),
            ("content", crate::json::Value::string("hi")),
        ]),
    ];
    (home, project, store, document)
}

#[test]
fn inactive_delete_holds_lease_and_preserves_lock_path() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    let journal = store.journal_path(&document.id);
    let lock = store.session_directory(&document.id).join("session.lock");
    assert!(store.delete(&document.id).is_err());
    assert!(journal.exists());
    drop(lease);
    let report = store.delete(&document.id).unwrap();
    assert!(report.files >= 1);
    assert!(!journal.exists());
    assert!(lock.is_file());
    assert!(store.acquire(&document.id).is_ok());
}

#[test]
fn failed_output_root_removal_preserves_journal_and_allows_a_later_delete() {
    let (_home, project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    let journal = store.journal_path(&document.id);
    let before = fs::read(&journal).unwrap();
    let root = store.session_directory(&document.id).join("outputs");
    let output = crate::output::Store::for_session(
        store.bucket.clone(),
        project.path().to_path_buf(),
        &document.id,
        crate::redact::Redactor::empty(),
    )
    .unwrap();
    drop(output.create().unwrap());
    let removal = store.removal(&document).unwrap();
    // A late file makes the final directory removal fail after prepared entries.
    fs::write(root.join("late-file"), "late").unwrap();
    let error = removal.remove().unwrap_err();
    assert!(error.contains("Output ownership was restored"), "{error}");
    assert_eq!(fs::read(&journal).unwrap(), before);
    drop(lease);
    store.delete(&document.id).unwrap();
    assert!(!journal.exists());
    assert!(!root.exists());
}

#[test]
fn missing_invalid_and_unrelated_ids_leave_files_untouched() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let journal = store.journal_path(&document.id);
    assert!(store.delete("../config").is_err());
    assert!(store.delete("999-1-1").is_err());
    assert!(!store.session_directory("999-1-1").exists());
    assert!(journal.exists());
    // A neighboring session keeps its journal, outputs and temporary files.
    let mut neighbor = document.clone();
    neighbor.id = format!("{}0", document.id);
    let lease = store.acquire(&neighbor.id).unwrap();
    lease.save(&neighbor).unwrap();
    drop(lease);
    let area = store.temporary_area(&neighbor.id).unwrap();
    let (_, kept) = area.file("keep.txt", true).unwrap();
    fs::write(&kept, "neighbor").unwrap();
    // Entries that are not owned sidecars are kept and reported.
    let malformed = store
        .session_directory(&document.id)
        .join("session.jsonl.damaged---");
    fs::write(&malformed, "other").unwrap();
    let report = store.delete(&document.id).unwrap();
    assert_eq!(report.kept, std::slice::from_ref(&malformed));
    assert_eq!(fs::read_to_string(malformed).unwrap(), "other");
    assert_eq!(fs::read_to_string(kept).unwrap(), "neighbor");
    let listing = store.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].id, neighbor.id);
    assert!(store.read(&neighbor.id).is_ok());
}

#[cfg(any(unix, windows))]
#[test]
fn linked_session_folder_is_rejected_before_anything_is_removed() {
    let (_home, project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    // Replace the session folder with a link to a copy of itself elsewhere.
    let target = Directory::new();
    let moved = target.path().join("moved");
    fs::rename(store.session_directory(&document.id), &moved).unwrap();
    crate::test_support::link_directory(&moved, &store.session_directory(&document.id));
    let error = store.delete(&document.id).unwrap_err();
    assert!(error.contains("not a regular directory"), "{error}");
    assert!(moved.join("session.jsonl").is_file());
    assert!(store.list().unwrap().sessions.is_empty());
    assert!(project.path().is_dir());
}

#[test]
fn invalid_bucket_is_rejected_before_creating_a_lock() {
    let (_home, _project, store, document) = fixture();
    fs::create_dir_all(store.bucket.parent().unwrap()).unwrap();
    fs::write(&store.bucket, "not a directory").unwrap();
    assert!(store.delete(&document.id).is_err());
    assert_eq!(
        fs::read_to_string(&store.bucket).unwrap(),
        "not a directory"
    );
}

#[cfg(any(unix, windows))]
#[test]
fn linked_bucket_is_rejected_before_writing_to_its_target() {
    let (_home, _project, store, document) = fixture();
    let target = Directory::new();
    let protected = target.path().join("outside.txt");
    fs::write(&protected, "outside").unwrap();
    fs::create_dir_all(store.bucket.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target.path(), &store.bucket).unwrap();
    #[cfg(windows)]
    {
        let junction = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(store.bucket.to_string_lossy().replace('/', "\\"))
            .arg(target.path().to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(junction.status.success(), "{junction:?}");
    }
    assert!(store.delete(&document.id).is_err());
    assert!(!target.path().join(&document.id).exists());
    assert_eq!(fs::read_to_string(protected).unwrap(), "outside");
    #[cfg(windows)]
    fs::remove_dir(&store.bucket).unwrap();
    #[cfg(unix)]
    fs::remove_file(&store.bucket).unwrap();
}

#[test]
fn launch_lookalikes_are_not_owned_by_the_session() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let dir = store.session_directory(&document.id);
    let files =
        ["persistent-123", "persistent-1-2-3", "persistent-4-5-6"].map(|name| dir.join(name));
    let contents = [
        "unrelated",
        "private notes",
        "jecode.launch.v1 999-9-9 persistent-4-5-6\napp",
    ];
    for (path, data) in files.iter().zip(contents) {
        fs::write(path, data).unwrap();
    }
    // Identifying unrelated files must not require permission to append to them.
    let writable = fs::metadata(&files[1]).unwrap().permissions();
    let mut readonly = writable.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&files[1], readonly).unwrap();
    let result = store.delete(&document.id);
    fs::set_permissions(&files[1], writable).unwrap();
    let report = result.unwrap();
    for (path, data) in files.iter().zip(contents) {
        assert!(report.kept.contains(path), "removed {path:?}");
        assert_eq!(fs::read_to_string(path).unwrap(), data);
    }
    assert!(!store.journal_path(&document.id).exists());
}

#[test]
fn oversized_ended_launch_does_not_block_deletion() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let dir = store.session_directory(&document.id);
    let path = dir.join("persistent-1-2-3");
    fs::write(
        &path,
        format!(
            "jecode.launch.v1 {} persistent-1-2-3\n{}",
            document.id,
            "x".repeat(2048)
        ),
    )
    .unwrap();
    assert!(matches!(
        legacy::for_deletion(&path),
        Ok(legacy::Record::Ended)
    ));
    store.delete(&document.id).unwrap();
    assert!(!path.exists() && !store.journal_path(&document.id).exists());
}

#[test]
fn ended_launch_records_are_removed_even_when_damaged() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    // A crash between creating and writing a record leaves it empty. No
    // guardian holds it, so it must not block deletion forever.
    let record = store
        .session_directory(&document.id)
        .join("persistent-1-2-3");
    fs::write(&record, "").unwrap();
    let report = store.delete(&document.id).unwrap();
    assert!(report.kept.is_empty());
    assert!(!record.exists());
    assert!(!store.journal_path(&document.id).exists());
}

#[test]
fn known_sidecars_are_removed_with_the_journal() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let journal = store.journal_path(&document.id);
    let folder = store.session_directory(&document.id);
    let sidecars = [
        "session.jsonl.damaged-1-2-3",
        "summary.json",
        "summary.tmp-1-2-3",
    ];
    for name in &sidecars {
        fs::write(folder.join(name), "owned").unwrap();
    }
    let report = store.delete(&document.id).unwrap();
    assert_eq!(report.files, 4);
    assert!(report.kept.is_empty());
    assert!(!journal.exists());
    for name in &sidecars {
        assert!(!folder.join(name).exists());
    }
    // The inert lock and its folder stay, and are not a saved conversation.
    assert!(folder.join("session.lock").is_file());
    assert!(store.list().unwrap().sessions.is_empty());
    assert!(store.list().unwrap().warnings.is_empty());
}

#[test]
fn deleting_a_current_session_leaves_older_copies_untouched() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let originals = [
        format!("{}.json", document.id),
        format!("{}.json.bak", document.id),
        format!("{}.json.damaged-1-2-3", document.id),
    ];
    for (index, name) in originals.iter().enumerate() {
        fs::write(store.bucket.join(name), format!("old data {index}")).unwrap();
    }
    store.delete(&document.id).unwrap();
    assert!(!store.journal_path(&document.id).exists());
    for (index, name) in originals.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(store.bucket.join(name)).unwrap(),
            format!("old data {index}")
        );
    }
}

#[test]
fn corrupt_or_foreign_durable_record_is_rejected_before_cleanup() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    drop(lease);
    let journal = store.journal_path(&document.id);
    let sidecar = store.summary_path(&document.id);
    for record in [
        "{broken\n",
        "{\"format\":\"jecode.session.journal\",\"format_version\":99}\n",
    ] {
        fs::write(&journal, record).unwrap();
        fs::write(&sidecar, "cache").unwrap();
        assert!(store.delete(&document.id).is_err());
        assert_eq!(fs::read_to_string(&journal).unwrap(), record);
        assert!(sidecar.exists());
    }
}

#[test]
fn special_sidecar_blocks_all_cleanup_and_ancillary_failure_keeps_journal() {
    let (_home, _project, store, document) = fixture();
    let lease = store.acquire(&document.id).unwrap();
    lease.save(&document).unwrap();
    let journal = store.journal_path(&document.id);
    let sidecar = store.summary_path(&document.id);
    if sidecar.exists() {
        fs::remove_file(&sidecar).unwrap();
    }
    fs::create_dir(&sidecar).unwrap();
    assert!(store.removal(&document).is_err());
    assert!(journal.exists());
    fs::remove_dir(&sidecar).unwrap();
    fs::write(&sidecar, "cache").unwrap();
    let removal = store.removal(&document).unwrap();
    fs::remove_file(&sidecar).unwrap();
    fs::create_dir(&sidecar).unwrap();
    assert!(removal.remove().is_err());
    assert!(journal.exists());
    drop(lease);
}

#[test]
fn fresh_session_removes_temporary_files_written_during_shutdown() {
    let (_home, _project, store, document) = fixture();
    let area = store.temporary_area(&document.id).unwrap();
    let root = area.ensure().unwrap();
    fs::write(root.join("orphan.txt"), "orphan").unwrap();
    let handle = crate::sessions::Handle::new(store, document, crate::redact::Redactor::empty());
    let report = handle
        .delete(&BTreeSet::new(), || {
            fs::write(root.join("last.log"), "stopped").unwrap();
        })
        .unwrap();
    assert_eq!(report.files, 3);
    assert_eq!(report.directories, 1);
    assert!(!area.path().exists());
}
