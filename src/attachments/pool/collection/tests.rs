use super::*;
use crate::test_support::{Directory, link_directory};

const PARENT: &str = "1-2-3";
const CHILD: &str = "4-5-6";

/// `sessions/1-2-3/collaboration`, where the parent keeps its collaborators.
fn collaboration(session: &Path) -> std::path::PathBuf {
    session.join("collaboration")
}

/// The child's own session folder inside the parent's collaborator home.
fn child_session(session: &Path) -> std::path::PathBuf {
    collaboration(session)
        .join("child-home")
        .join("sessions")
        .join(CHILD)
}

fn released(pool: &Pool, session: &Path, ids: &[&str]) -> Result<usize, String> {
    pool.collect(
        session,
        &BTreeSet::new(),
        &ids.iter().map(|id| id.to_string()).collect(),
    )
}

#[test]
fn released_parent_asset_survives_in_retained_child_journal() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    let child = child_session(&session);
    fs::create_dir_all(&child).unwrap();
    let pool = Pool::new(session.join("attachments"));
    let kept = pool.import_bytes("kept.txt", b"child reference").unwrap();
    let orphan = pool.import_bytes("orphan.txt", b"unused").unwrap();

    // The parent journal has been deleted, while closing the collaborator
    // retained its journal beneath child-home.
    fs::write(child.join("session.jsonl"), kept.reference()).unwrap();
    fs::write(child.join("session.lock"), "").unwrap();
    fs::write(
        collaboration(&session).join("parent-1.json"),
        "retained collaboration",
    )
    .unwrap();
    assert_eq!(released(&pool, &session, &[&kept.id, &orphan.id]), Ok(1));
    assert!(pool.load(&kept.id).is_ok());
    assert!(pool.load(&orphan.id).is_err());
}

#[test]
fn retained_manifest_can_keep_a_reference_without_parent_journal() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    let parent = collaboration(&session);
    fs::create_dir_all(&parent).unwrap();
    // Only the inert lock is left of the deleted parent's own records.
    fs::write(session.join("session.lock"), "").unwrap();
    let pool = Pool::new(session.join("attachments"));
    let kept = pool
        .import_bytes("kept.txt", b"manifest reference")
        .unwrap();
    fs::write(parent.join("parent-1.json"), kept.reference()).unwrap();

    assert_eq!(released(&pool, &session, &[&kept.id]), Ok(0));
    assert!(pool.load(&kept.id).is_ok());
}

#[test]
fn session_and_recovery_files_keep_their_assets() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    fs::create_dir_all(&session).unwrap();
    let pool = Pool::new(session.join("attachments"));
    let journal = pool.import_bytes("journal.txt", b"a").unwrap();
    let damaged = pool.import_bytes("damaged.txt", b"b").unwrap();
    let summary = pool.import_bytes("summary.txt", b"c").unwrap();
    let orphan = pool.import_bytes("orphan.txt", b"d").unwrap();
    fs::write(session.join("session.jsonl"), journal.reference()).unwrap();
    fs::write(
        session.join("session.jsonl.damaged-1-1-1"),
        damaged.reference(),
    )
    .unwrap();
    fs::write(session.join("summary.tmp-1-1-1"), summary.reference()).unwrap();

    assert_eq!(
        released(
            &pool,
            &session,
            &[&journal.id, &damaged.id, &summary.id, &orphan.id]
        ),
        Ok(1)
    );
    for kept in [&journal, &damaged, &summary] {
        assert!(pool.load(&kept.id).is_ok());
    }
    assert!(pool.load(&orphan.id).is_err());
}

#[test]
fn outputs_temporary_files_and_historical_copies_are_not_records() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    let pool = Pool::new(session.join("attachments"));
    let orphan = pool.import_bytes("orphan.txt", b"unused").unwrap();
    let copy = collaboration(&session).join("a1/tree");
    for folder in [
        session.join("outputs"),
        session.join("tmp"),
        copy.clone(),
        child_session(&session).join("tmp"),
        child_session(&session).join("outputs"),
    ] {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("notes.jsonl"), orphan.reference()).unwrap();
    }
    fs::write(session.join("session.jsonl"), "{}").unwrap();

    assert_eq!(released(&pool, &session, &[&orphan.id]), Ok(1));
    assert!(pool.load(&orphan.id).is_err());
    assert_eq!(
        fs::read_to_string(copy.join("notes.jsonl")).unwrap(),
        orphan.reference()
    );
}

#[test]
fn unreadable_child_journal_stops_collection_before_removal() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    let child = child_session(&session);
    fs::create_dir_all(child.join("session.jsonl")).unwrap();
    let pool = Pool::new(session.join("attachments"));
    let asset = pool.import_bytes("asset.txt", b"owned").unwrap();

    assert!(
        released(&pool, &session, &[&asset.id])
            .unwrap_err()
            .contains("not a file")
    );
    assert!(pool.load(&asset.id).is_ok());
}

#[cfg(unix)]
#[test]
fn a_special_child_journal_stops_collection_before_removal() {
    let root = Directory::new();
    let session = root.path().join("sessions").join(PARENT);
    let child = child_session(&session);
    fs::create_dir_all(&child).unwrap();
    let journal = child.join("session.jsonl");
    let status = std::process::Command::new(crate::native::helper("process_unix").unwrap())
        .arg("fifo")
        .arg(&journal)
        .status()
        .unwrap();
    assert!(status.success());
    let pool = Pool::new(session.join("attachments"));
    let asset = pool.import_bytes("asset.txt", b"owned").unwrap();

    assert!(
        released(&pool, &session, &[&asset.id])
            .unwrap_err()
            .contains("not a regular file")
    );
    assert!(pool.load(&asset.id).is_ok());
}

#[test]
fn linked_child_home_or_session_folder_is_not_followed_or_collected() {
    let outside = Directory::new();
    for linked in [
        |session: &Path| collaboration(session).join("child-home"),
        |session: &Path| child_session(session),
    ] {
        let root = Directory::new();
        let session = root.path().join("sessions").join(PARENT);
        let link = linked(&session);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        link_directory(outside.path(), &link);
        let pool = Pool::new(session.join("attachments"));
        let asset = pool.import_bytes("asset.txt", b"owned").unwrap();

        assert!(released(&pool, &session, &[&asset.id]).is_err());
        assert!(pool.load(&asset.id).is_ok());
    }
}
