use super::super::walk::{Source, Walk};
use super::{Cancellation, Directory, Value, fs, link_directory, put};

#[test]
fn a_session_parent_cannot_redirect_queued_metadata_listing_or_file_reads() {
    let home = Directory::new();
    let outside = Directory::new();
    put(home.path(), "session/tmp/child/report", "inside");
    put(outside.path(), "tmp/child/report", "outside");
    put(outside.path(), "tmp/child/extra", "unexpected");
    let root = fs::canonicalize(home.path().join("session/tmp")).unwrap();
    let token = Cancellation::default();
    let mut walk = Walk::start(
        &root,
        root.clone(),
        Source::Temporary,
        &Value::object([]),
        true,
        &token,
    )
    .unwrap()
    .shallower_first();
    assert_eq!(walk.next().unwrap().unwrap().relative, "child");
    let session = root.parent().unwrap();
    // Windows denies the rename while the walk owns its directory handles.
    // Linux permits it but must keep using the original directory descriptor.
    match fs::rename(session, home.path().join("moved")) {
        Ok(()) => link_directory(outside.path(), session),
        Err(error) if cfg!(windows) => assert!(matches!(error.raw_os_error(), Some(5 | 32))),
        Err(error) => panic!("could not replace the session directory: {error}"),
    }
    let next = walk.next().unwrap();
    #[cfg(windows)]
    let entry = next.unwrap();
    #[cfg(unix)]
    let Some(entry) = next else {
        // WSL's Windows mount can invalidate lookups through a moved descriptor
        // (ENXIO). Only accept an explicit failure, never an empty success or
        // a fallback read through the replacement path.
        let error = walk.open_file(&root.join("child/report")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(6));
        assert_eq!(walk.errors_count, 1);
        assert_eq!(
            walk.errors[0].get("path"),
            Some(&Value::string("tmp:child"))
        );
        assert_eq!(
            walk.errors[0].get("error"),
            Some(&Value::string(error.to_string()))
        );
        return;
    };
    assert_eq!(entry.relative, "child/report");
    assert_eq!(entry.size, 6);
    let file = walk.open_file(&entry.absolute).unwrap();
    assert_eq!(std::io::read_to_string(file).unwrap(), "inside");
    assert!(walk.next().unwrap().is_none());
    assert_eq!(walk.errors_count, 0);
}

#[cfg(unix)]
#[test]
fn named_search_needs_traversal_not_directory_read_permission() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = super::Fixture::new();
    let root = fixture.root();
    put(&root, "private/probe.txt", "needle");
    let private = root.join("private");
    let previous = fs::metadata(&private).unwrap().permissions();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o111)).unwrap();
    let result = fixture.search("tmp:private/probe.txt", "needle");
    fs::set_permissions(private, previous).unwrap();
    assert_eq!(super::paths(&result, "matches"), ["tmp:private/probe.txt"]);
}
