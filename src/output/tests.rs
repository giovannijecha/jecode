use super::*;
use crate::{effort::Effort, json::Value, test_support::Directory};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn document(project: &Path) -> crate::sessions::Document {
    crate::sessions::Document::new(
        project.to_path_buf(),
        "fixture/model".into(),
        Effort::Default,
    )
    .unwrap()
}

#[test]
fn fragmented_credentials_are_masked_in_durable_output() {
    let directory = Directory::new();
    let store = Store::new(
        directory.path().join("logs"),
        Redactor::new("test-secret-credential".into()),
    );
    let mut logs = store.create().unwrap();
    let original = "before test-secret-credential after crab\n";
    for byte in original.as_bytes() {
        logs.stdout.write(&[*byte]).unwrap();
    }
    logs.stdout.finish().unwrap();
    assert_eq!(
        fs::read_to_string(store.resolve(&logs.stdout_ref).unwrap()).unwrap(),
        "before [redacted] after crab\n"
    );
    assert!(store.resolve("output:../../config:stdout").is_err());
}

#[test]
fn utf16le_credentials_are_masked_before_output_is_saved_or_observed() {
    let directory = Directory::new();
    let secret = "fixture-🦀-quoted\"credential";
    let store = Store::new(directory.path().join("logs"), Redactor::new(secret.into()));
    for (bom, token) in [
        ("\u{feff}", secret),
        ("", "fixture-🦀-quoted\\\"credential"),
    ] {
        let mut logs = store.create().unwrap();
        let path = store.resolve(&logs.stdout_ref).unwrap();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let shown = observed.clone();
        logs.stdout
            .on_output(Arc::new(AtomicUsize::new(1)), move |bytes, _, _| {
                shown.lock().unwrap().extend_from_slice(bytes);
            });
        let before = format!("{bom}before ");
        let raw = utf16(&format!("{before}{token} normal neighbor\r\n"));
        let split = utf16(&before).len() + 9; // middle of a code unit
        logs.stdout.write(&raw[..split]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), utf16(&before));
        for chunk in raw[split..].chunks(3) {
            logs.stdout.write(chunk).unwrap();
        }
        logs.stdout.finish().unwrap();
        let expected = utf16(&format!("{before}[redacted] normal neighbor\r\n"));
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(*observed.lock().unwrap(), expected);
    }
}

#[test]
fn utf16le_output_preserves_code_units_around_aligned_matches() {
    let directory = Directory::new();
    let secret = "fixture-aligned";
    let store = Store::new(directory.path().join("logs"), Redactor::new(secret.into()));
    // These are unrelated characters when decoded: the byte sequence of the
    // wide credential occurs only at an odd (non-code-unit) boundary here.
    let mut neighbor = vec![b'!'];
    neighbor.extend(utf16(secret));
    neighbor.push(b'!');
    let mut raw = neighbor.clone();
    raw.extend(utf16(secret));
    raw.extend(utf16(" normal tail\n"));
    let mut logs = store.create().unwrap();
    for chunk in raw.chunks(3) {
        logs.stderr.write(chunk).unwrap();
    }
    logs.stderr.finish().unwrap();
    neighbor.extend(utf16("[redacted] normal tail\n"));
    assert_eq!(
        fs::read(store.resolve(&logs.stderr_ref).unwrap()).unwrap(),
        neighbor
    );
}

#[test]
fn utf16le_renewal_rechecks_alignment_in_the_saved_overlap() {
    let directory = Directory::new();
    let credentials = Redactor::empty();
    let store = Store::new(directory.path().join("logs"), credentials.clone());
    let mut logs = store.create().unwrap();
    let before = "normal neighbor ".repeat(4);
    // The overlap read starts on an odd byte even though the token starts
    // on an even byte. The already saved prefix must be replaced on disk.
    logs.stdout
        .write(&utf16(&format!("{before}renewed-wide-")))
        .unwrap();
    credentials.add_secret("renewed-wide-fixture-token".into());
    logs.stdout.write(&utf16("fixture-token after\n")).unwrap();
    logs.stdout.finish().unwrap();
    assert_eq!(
        fs::read(store.resolve(&logs.stdout_ref).unwrap()).unwrap(),
        utf16(&format!("{before}[redacted] after\n"))
    );
}

#[test]
fn credential_renewal_never_replays_published_bytes_or_drops_a_false_prefix() {
    let directory = Directory::new();
    let credentials = Redactor::new("initial-secret".into());
    let store = Store::new(directory.path().join("logs"), credentials.clone());
    let mut logs = store.create().unwrap();
    logs.stdout.write(b"initial-secret prefix-").unwrap();
    credentials.add_secret("prefix-value".into());
    logs.stdout.write(b"val").unwrap();
    credentials.add_secret("other-value".into());
    logs.stdout.write(b"id and other-").unwrap();
    logs.stdout.write(b"value").unwrap();
    logs.stdout.finish().unwrap();
    assert_eq!(
        fs::read_to_string(store.resolve(&logs.stdout_ref).unwrap()).unwrap(),
        "[redacted] prefix-valid and [redacted]"
    );
}

#[test]
fn credential_renewal_overwrites_flushed_prefix_when_secret_completes_across_boundary() {
    let directory = Directory::new();
    let credentials = Redactor::new("initial-secret".into());
    let store = Store::new(directory.path().join("logs"), credentials.clone());
    let mut logs = store.create().unwrap();
    logs.stdout.write(b"ok renewed-token-").unwrap();
    credentials.add_secret("renewed-token-secret-tail-1234567890".into());
    logs.stdout.write(b"secret-tail-1234567890 done").unwrap();
    logs.stdout.finish().unwrap();
    assert_eq!(
        fs::read_to_string(store.resolve(&logs.stdout_ref).unwrap()).unwrap(),
        "ok [redacted] done"
    );
}

#[test]
fn owned_outputs_are_lazy_and_cross_session_references_survive_reconfiguration() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let first = document(project.path());
    let second = document(project.path());
    let first_store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &first.id,
        Redactor::empty(),
    )
    .unwrap();
    assert!(!root.exists());
    let mut logs = first_store.create().unwrap();
    logs.stdout.write(b"first session").unwrap();
    logs.stdout.finish().unwrap();
    let reference = logs.stdout_ref.clone();
    assert!(reference.starts_with(&format!("output:{}:", first.id)));
    assert!(
        root.join(&first.id)
            .join("outputs")
            .join(".jecode-output.json")
            .is_file()
    );
    drop(logs);

    let second_store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &second.id,
        Redactor::empty(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(second_store.resolve(&reference).unwrap()).unwrap(),
        "first session"
    );
    let mut logs = second_store.create().unwrap();
    logs.stderr.write(b"second session").unwrap();
    logs.stderr.finish().unwrap();
    assert_eq!(
        fs::read_to_string(first_store.resolve(&logs.stderr_ref).unwrap()).unwrap(),
        "second session"
    );
    for reference in [
        "output:../../escape:1:stdout",
        "output:1:../../escape:stderr",
        "output:1:2:stdout:extra",
        "output:1:2:other",
    ] {
        assert!(second_store.resolve(reference).is_err(), "{reference}");
    }
}

#[test]
fn cloned_stores_can_create_first_owned_outputs_concurrently() {
    let home = Directory::new();
    let project = Directory::new();
    let owner = document(project.path());
    let store = Store::for_session(
        home.path().join("outputs"),
        project.path().to_path_buf(),
        &owner.id,
        Redactor::new("private-token".into()),
    )
    .unwrap();
    let barrier = Arc::new(Barrier::new(4));
    let references = std::thread::scope(|scope| {
        let workers = (0..4)
            .map(|_| {
                let store = store.clone();
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    barrier.wait();
                    let mut logs = store.create().unwrap();
                    logs.stdout.write(b"private-").unwrap();
                    logs.stdout.write(b"token").unwrap();
                    logs.stdout.finish().unwrap();
                    logs.stderr.finish().unwrap();
                    logs.stdout_ref
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        references
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    for reference in references {
        assert_eq!(
            fs::read_to_string(store.resolve(&reference).unwrap()).unwrap(),
            "[redacted]"
        );
    }
}

#[test]
fn removal_cleans_orphans_and_leaves_unscoped_legacy_files() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let mut selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    let logs = store.create().unwrap();
    let owned = root.join(&selected.id).join("outputs");
    drop(logs);
    fs::write(owned.join("orphan.stdout"), b"unreferenced").unwrap();
    fs::create_dir(owned.join("nested")).unwrap();
    fs::write(owned.join("nested").join("extra"), b"extra").unwrap();
    fs::write(root.join("8-8-8.stdout"), b"shared legacy").unwrap();
    selected.messages.push(Value::object([
        ("role", Value::string("tool")),
        (
            "content",
            Value::string(
                Value::object([
                    ("stdout_file", Value::string("output:8-8-8:stdout")),
                    ("stderr_file", Value::string("output:8-8-8:stdout")),
                ])
                .encode(),
            ),
        ),
    ]));
    let prepared = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap();
    let removed = prepared.remove().unwrap();
    assert_eq!(removed.files, 5); // two streams, orphan, nested file, marker
    assert_eq!(removed.directories, 2);

    assert!(!owned.exists());
    // The session folder itself belongs to the session's storage, not here.
    assert!(root.join(&selected.id).is_dir());
    assert_eq!(
        fs::read(root.join("8-8-8.stdout")).unwrap(),
        b"shared legacy"
    );
    // A session's store saves only scoped references; an unscoped one names
    // the earlier flat layout, which no session store resolves.
    let error = store.resolve("output:8-8-8:stdout").unwrap_err();
    assert!(error.contains("not saved for this conversation"), "{error}");
}

#[test]
fn absent_output_directory_is_not_created_during_removal() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("missing");
    let selected = document(project.path());
    let removed = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap()
    .remove()
    .unwrap();
    assert_eq!(removed.files, 0);
    assert_eq!(removed.directories, 0);
    assert!(!root.exists());
}

#[test]
fn foreign_or_missing_marker_preserves_existing_output() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    let logs = store.create().unwrap();
    drop(logs);
    let owned = root.join(&selected.id).join("outputs");
    let marker = owned.join(".jecode-output.json");
    let original = fs::read(&marker).unwrap();
    let foreign = Directory::new();
    fs::write(
        &marker,
        Value::object([
            ("format", Value::string("jecode.output")),
            ("format_version", Value::number(1)),
            ("directory", Value::string(foreign.path().to_string_lossy())),
            ("session_id", Value::string(&selected.id)),
        ])
        .encode(),
    )
    .unwrap();
    assert!(
        prepare_removal(
            &root,
            project.path(),
            &selected.id,
            &selected.id,
            &selected.directory,
        )
        .is_err()
    );
    assert!(store.create().is_err());
    assert!(owned.join(".jecode-output.json").exists());
    fs::write(&marker, b"{}").unwrap();
    assert!(
        prepare_removal(
            &root,
            project.path(),
            &selected.id,
            &selected.id,
            &selected.directory,
        )
        .is_err()
    );
    fs::write(&marker, original).unwrap();
    fs::remove_file(&marker).unwrap();
    assert!(
        prepare_removal(
            &root,
            project.path(),
            &selected.id,
            &selected.id,
            &selected.directory,
        )
        .is_err()
    );
    assert!(owned.exists());
}

#[test]
fn directory_links_block_output_removal_even_when_temporary_links_are_allowed() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    let logs = store.create().unwrap();
    let target = store.resolve(&logs.stdout_ref).unwrap();
    drop(logs);
    let link = target.parent().unwrap().join("linked");
    crate::test_support::link_directory(project.path(), &link);
    let error = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .err()
    .unwrap();
    assert!(
        error.contains("linked") && error.contains("retry"),
        "{error}"
    );
    assert!(target.is_file());
    assert!(fs::read_link(link).is_ok());
}

#[cfg(windows)]
#[test]
fn linked_output_entry_blocks_removal_and_resolution_when_symlinks_are_available() {
    use std::os::windows::fs::symlink_file;
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    let logs = store.create().unwrap();
    let target = store.resolve(&logs.stdout_ref).unwrap();
    drop(logs);
    let link = root.join(&selected.id).join("outputs").join("9-9-9.stdout");
    if symlink_file(&target, &link).is_err() {
        return; // Windows requires Developer Mode or the symlink privilege.
    }
    assert!(
        store
            .resolve(&format!("output:{}:9-9-9:stdout", selected.id))
            .is_err()
    );
    assert!(
        prepare_removal(
            &root,
            project.path(),
            &selected.id,
            &selected.id,
            &selected.directory,
        )
        .is_err()
    );
    assert!(target.exists());
}

#[cfg(unix)]
#[test]
fn linked_output_entry_blocks_removal_and_resolution() {
    use std::os::unix::fs::symlink;
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    let logs = store.create().unwrap();
    let target = store.resolve(&logs.stdout_ref).unwrap();
    drop(logs);
    let link = root.join(&selected.id).join("outputs").join("9-9-9.stdout");
    symlink(&target, &link).unwrap();
    assert!(
        store
            .resolve(&format!("output:{}:9-9-9:stdout", selected.id))
            .is_err()
    );
    assert!(
        prepare_removal(
            &root,
            project.path(),
            &selected.id,
            &selected.id,
            &selected.directory,
        )
        .is_err()
    );
    assert!(target.exists());
}

#[cfg(unix)]
#[test]
fn failed_final_directory_removal_restores_owner_for_retry() {
    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    drop(store.create().unwrap());
    let removal = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap();
    let owned = root.join(&selected.id).join("outputs");
    fs::write(owned.join("late-file"), b"late").unwrap();
    let error = removal.remove().err().unwrap();
    assert!(error.contains("Output ownership was restored"), "{error}");
    assert!(owned.join(".jecode-output.json").is_file());
    let retry = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap();
    let removed = retry.remove().unwrap();
    assert_eq!(removed.files, 2); // late file and restored marker
    assert_eq!(removed.directories, 1);
    assert!(!owned.exists());
}

#[cfg(unix)]
#[test]
fn parent_permissions_failure_retains_owner_for_retry() {
    use std::os::unix::fs::PermissionsExt;

    let home = Directory::new();
    let project = Directory::new();
    let root = home.path().join("outputs");
    let selected = document(project.path());
    let store = Store::for_session(
        root.clone(),
        project.path().to_path_buf(),
        &selected.id,
        Redactor::empty(),
    )
    .unwrap();
    drop(store.create().unwrap());
    let removal = prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap();
    let previous = fs::metadata(&root).unwrap().permissions();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    let result = removal.remove();
    fs::set_permissions(&root, previous).unwrap();
    let Err(error) = result else {
        return; // A privileged test process may bypass directory permissions.
    };
    assert!(error.contains("Output ownership was restored"), "{error}");
    assert!(
        root.join(&selected.id)
            .join("outputs")
            .join(".jecode-output.json")
            .is_file()
    );
    prepare_removal(
        &root,
        project.path(),
        &selected.id,
        &selected.id,
        &selected.directory,
    )
    .unwrap()
    .remove()
    .unwrap();
    assert!(!root.join(&selected.id).join("outputs").exists());
}
