use super::super::{Mode, Workspace, tests::fixture};
use super::{remove, stage};
use crate::{json::Value, test_support::Directory};
use std::fs;
use std::path::Path;

fn install(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    stage(path, bytes, mode)?.install()
}

#[cfg(windows)]
fn set_readonly(path: &Path, readonly: bool) {
    super::super::files::apply_mode(path, u32::from(readonly)).unwrap();
}

fn review_token(workspace: &Workspace) -> String {
    workspace
        .inspect()
        .unwrap()
        .get("review_token")
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

fn install_first_version(workspace: &Workspace) -> String {
    fs::write(workspace.root().join("tracked.txt"), "version one\n").unwrap();
    let token = review_token(workspace);
    let result = workspace
        .integrate(&["tracked.txt".into()], &token)
        .unwrap();
    assert_eq!(
        result.get("applied").unwrap().as_array().unwrap(),
        &[Value::string("tracked.txt")]
    );
    token
}

#[test]
fn reviewed_file_diff_shows_current_project_on_conflict() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    install_first_version(&workspace);
    fs::write(project.join("tracked.txt"), "main edit\n").unwrap();
    fs::write(workspace.root().join("tracked.txt"), "head\n").unwrap();

    let page = workspace.inspect_file("tracked.txt", 0, 1024).unwrap();
    assert_eq!(
        page.get("before")
            .unwrap()
            .get("content")
            .and_then(Value::as_str),
        Some("main edit\n")
    );
    assert_eq!(
        page.get("after")
            .unwrap()
            .get("content")
            .and_then(Value::as_str),
        Some("head\n")
    );
    let review = workspace.inspect().unwrap();
    let entry = &review.get("changed").unwrap().as_array().unwrap()[0];
    assert_eq!(entry.get("conflict"), Some(&Value::Bool(true)));
    workspace.close().unwrap();
}

#[test]
fn reviewed_file_pages_past_the_shorter_side() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    let path = "tracked.txt";
    let child = workspace.root().join(path);
    fs::write(&child, "x".repeat(64)).unwrap();
    let applied = workspace
        .integrate(&[path.into()], &review_token(&workspace))
        .unwrap();
    assert_eq!(
        applied
            .get("applied")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        1
    );
    fs::write(&child, "head\n").unwrap();

    let page = workspace.inspect_file(path, 16, 8).unwrap();
    let before = page.get("before").unwrap();
    let after = page.get("after").unwrap();
    assert_eq!(
        before.get("content").and_then(Value::as_str),
        Some("xxxxxxxx")
    );
    assert_eq!(
        before.get("next_offset").and_then(Value::as_usize),
        Some(24)
    );
    assert_eq!(after.get("content").and_then(Value::as_str), Some(""));
    assert_eq!(after.get("size").and_then(Value::as_usize), Some(5));
    assert_eq!(after.get("next_offset"), Some(&Value::Null));
    assert!(workspace.inspect_file(path, 65, 8).is_err());
    workspace.close().unwrap();
}

#[cfg(windows)]
#[test]
fn reviewed_file_requires_durable_intent() {
    use std::os::windows::fs::OpenOptionsExt;

    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    install_first_version(&workspace);
    fs::write(workspace.root().join("tracked.txt"), "version two\n").unwrap();
    let paths = ["tracked.txt".to_owned()];
    let token = review_token(&workspace);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(workspace.storage.join("integrations.json"))
        .unwrap();
    let result = workspace.integrate(&paths, &token).unwrap();
    assert_eq!(
        result
            .get("applied")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        result
            .get("failed")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fs::read_to_string(project.join("tracked.txt")).unwrap(),
        "version one\n"
    );

    drop(held);
    assert_eq!(review_token(&workspace), token);
    let result = workspace.integrate(&paths, &token).unwrap();
    assert_eq!(
        result.get("applied").and_then(Value::as_array).unwrap(),
        &[Value::string("tracked.txt")]
    );
    workspace.close().unwrap();
}

#[cfg(windows)]
#[test]
fn reviewed_file_deletion_accepts_a_read_only_file() {
    let (_temp, project, storage) = fixture();
    let parent = project.join("tracked.txt");
    set_readonly(&parent, true);
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    remove(&workspace.root().join("tracked.txt")).unwrap();
    let result = workspace
        .integrate(&["tracked.txt".into()], &review_token(&workspace))
        .unwrap();
    assert_eq!(
        result
            .get("applied")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        1,
        "{result:?}"
    );
    assert!(
        result
            .get("failed")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty(),
        "{result:?}"
    );
    assert!(!parent.exists());
    workspace.close().unwrap();
}

#[test]
fn reviewed_file_rejects_malformed_reference() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    install_first_version(&workspace);
    let state_path = workspace.storage.join("integrations.json");
    let saved = fs::read_to_string(&state_path).unwrap();
    let Value::Object(mut marker) = crate::json::parse(&saved).unwrap() else {
        panic!("Workspace marker must be an object");
    };
    marker.insert(
        "applied_files".into(),
        Value::object([("tracked.txt", Value::string("invalid fingerprint"))]),
    );
    fs::write(state_path, Value::Object(marker).encode()).unwrap();

    assert!(
        workspace
            .inspect()
            .unwrap_err()
            .contains("applied file reference")
    );
    assert_eq!(
        fs::read_to_string(project.join("tracked.txt")).unwrap(),
        "version one\n"
    );
    workspace.close().unwrap();
}

#[test]
fn parent_change_to_original_still_conflicts_with_a_follow_up() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    install_first_version(&workspace);
    let parent = project.join("tracked.txt");
    fs::write(&parent, "head\n").unwrap();
    fs::write(workspace.root().join("tracked.txt"), "version two\n").unwrap();
    let result = workspace
        .integrate(&["tracked.txt".into()], &review_token(&workspace))
        .unwrap();
    assert!(
        result
            .get("applied")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    let conflicts = result.get("conflicts").unwrap().as_array().unwrap();
    assert_eq!(
        conflicts[0].get("reason").and_then(Value::as_str),
        Some("project_changed_since_baseline")
    );
    assert_eq!(fs::read_to_string(&parent).unwrap(), "head\n");
    workspace.close().unwrap();
}

#[test]
fn follow_up_rejects_stale_reviews_after_either_copy_changes() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    let first = install_first_version(&workspace);
    let child = workspace.root().join("tracked.txt");
    let parent = project.join("tracked.txt");
    let paths = ["tracked.txt".to_owned()];
    fs::write(&child, "version two\n").unwrap();
    let stale = |token: &str| {
        assert!(
            workspace
                .integrate(&paths, token)
                .unwrap_err()
                .contains("changed since review")
        )
    };
    stale(&first);
    let second = review_token(&workspace);
    fs::write(&child, "late child edit\n").unwrap();
    stale(&second);
    assert_eq!(fs::read_to_string(&parent).unwrap(), "version one\n");
    let third = review_token(&workspace);
    fs::write(&parent, "late parent edit\n").unwrap();
    stale(&third);
    assert_eq!(fs::read_to_string(&parent).unwrap(), "late parent edit\n");
    assert_eq!(fs::read_to_string(&child).unwrap(), "late child edit\n");
    workspace.close().unwrap();
}

#[test]
fn already_current_does_not_establish_a_follow_up_reference() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    let child = workspace.root().join("tracked.txt");
    let parent = project.join("tracked.txt");
    let paths = ["tracked.txt".to_owned()];
    fs::write(&child, "same edit\n").unwrap();
    fs::write(&parent, "same edit\n").unwrap();
    let first = workspace
        .integrate(&paths, &review_token(&workspace))
        .unwrap();
    assert_eq!(
        first.get("already_current").unwrap().as_array().unwrap(),
        &[Value::string("tracked.txt")]
    );
    fs::write(&child, "different edit\n").unwrap();
    let next = workspace
        .integrate(&paths, &review_token(&workspace))
        .unwrap();
    assert_eq!(next.get("conflicts").unwrap().as_array().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(&parent).unwrap(), "same edit\n");
    workspace.close().unwrap();
}

#[cfg(windows)]
#[test]
fn failed_follow_up_rename_keeps_the_last_installed_version() {
    use std::os::windows::fs::OpenOptionsExt;

    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    install_first_version(&workspace);
    let parent = project.join("tracked.txt");
    let paths = ["tracked.txt".to_owned()];
    fs::write(workspace.root().join("tracked.txt"), "version two\n").unwrap();
    let token = review_token(&workspace);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(&parent)
        .unwrap();
    let failed = workspace.integrate(&paths, &token).unwrap();
    assert!(
        failed
            .get("applied")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    let failed = failed.get("failed").unwrap().as_array().unwrap();
    assert!(
        failed[0]
            .get("reason")
            .and_then(Value::as_str)
            .unwrap()
            .contains("Could not install")
    );
    assert_eq!(fs::read_to_string(&parent).unwrap(), "version one\n");
    drop(held);
    assert_eq!(review_token(&workspace), token);
    let retried = workspace.integrate(&paths, &token).unwrap();
    assert_eq!(
        retried.get("applied").unwrap().as_array().unwrap(),
        &[Value::string("tracked.txt")]
    );
    assert_eq!(fs::read_to_string(&parent).unwrap(), "version two\n");
    workspace.close().unwrap();
}

#[test]
fn dropping_staged_file_leaves_destination_untouched() {
    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    fs::write(&path, b"original").unwrap();
    let pending = stage(&path, &b"replacement"[..], 0o644).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"original");
    drop(pending);
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn installs_readonly_file_with_exact_bytes() {
    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    fs::write(&path, b"original").unwrap();
    set_readonly(&path, true);

    install(&path, b"replacement", 1).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    assert!(fs::metadata(&path).unwrap().permissions().readonly());
    set_readonly(&path, false);
}

#[cfg(windows)]
#[test]
fn failed_install_restores_readonly_target() {
    use std::os::windows::fs::OpenOptionsExt;

    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    fs::write(&path, b"original").unwrap();
    set_readonly(&path, true);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE; deny delete.
        .open(&path)
        .unwrap();

    assert!(install(&path, b"replacement", 0).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert!(fs::metadata(&path).unwrap().permissions().readonly());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    drop(held);
    set_readonly(&path, false);
}

#[cfg(windows)]
#[test]
fn failed_remove_restores_readonly_target() {
    use std::os::windows::fs::OpenOptionsExt;

    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    fs::write(&path, b"original").unwrap();
    set_readonly(&path, true);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE; deny delete.
        .open(&path)
        .unwrap();

    assert!(remove(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert!(fs::metadata(&path).unwrap().permissions().readonly());
    drop(held);
    set_readonly(&path, false);
}

#[cfg(windows)]
#[test]
fn dropping_readonly_staged_file_removes_it() {
    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    let pending = stage(&path, &b"replacement"[..], 1).unwrap();
    drop(pending);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn replacing_then_removing_hardlink_does_not_change_alias_mode() {
    use std::os::unix::fs::PermissionsExt;

    let directory = Directory::new();
    let path = directory.path().join("document.txt");
    let alias = directory.path().join("alias.txt");
    fs::write(&path, b"original").unwrap();
    fs::hard_link(&path, &alias).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();

    install(&path, b"replacement", 0o640).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
        0o640
    );
    assert_eq!(fs::read(&alias).unwrap(), b"original");
    assert_eq!(
        fs::metadata(&alias).unwrap().permissions().mode() & 0o7777,
        0o400
    );

    remove(&path).unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(&alias).unwrap(), b"original");
    assert_eq!(
        fs::metadata(&alias).unwrap().permissions().mode() & 0o7777,
        0o400
    );
}
