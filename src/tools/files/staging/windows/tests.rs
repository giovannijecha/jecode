use super::*;
use crate::file_change::MAX_DIFF_BYTES;
use crate::json::Value;
use crate::test_support::Directory;
use crate::tools::files;
use std::fs;

// A dummy SID (no account lookup), not a grant to any real user. The current
// user is the only real principal granted access by these fixture descriptors.
const INHERITABLE: &str = "D:P(A;OICI;FA;;;{owner})(A;OICI;GR;;;S-1-5-21-1-2-3-4242)";
const PRIVATE: &str = "D:P(D;;GR;;;S-1-5-21-1-2-3-4242)(A;;FA;;;{owner})";
const CHANGED: &str = "D:P(A;;FA;;;{owner})";

fn acl_command(path: &Path, script: &str, sddl: &str) -> String {
    let output = crate::native::powershell()
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .env("JECODE_TEST_FILE", crate::disk::plain(path))
        .env("JECODE_TEST_DACL", sddl)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn set_dacl(path: &Path, sddl: &str) {
    acl_command(
        path,
        r#"
$ErrorActionPreference = 'Stop'
$path = $env:JECODE_TEST_FILE
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$sddl = $env:JECODE_TEST_DACL.Replace('{owner}', $sid)
if ([IO.Directory]::Exists($path)) {
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetSecurityDescriptorSddlForm($sddl, 'Access')
    [IO.Directory]::SetAccessControl($path, $acl)
} else {
    $acl = [Security.AccessControl.FileSecurity]::new()
    $acl.SetSecurityDescriptorSddlForm($sddl, 'Access')
    [IO.File]::SetAccessControl($path, $acl)
}
"#,
        sddl,
    );
}

fn snapshot(path: &Path) -> String {
    acl_command(
        path,
        r#"
$ErrorActionPreference = 'Stop'
$sections = [Security.AccessControl.AccessControlSections]'Access,Owner,Group'
[IO.File]::GetAccessControl($env:JECODE_TEST_FILE, $sections).GetSecurityDescriptorSddlForm($sections)
"#,
        "",
    )
}

fn fixture(text: &str, protected: bool) -> (Directory, std::path::PathBuf, String) {
    let directory = Directory::new();
    let root = directory.path().canonicalize().unwrap();
    set_dacl(&root, INHERITABLE);
    let path = root.join("synthetic.txt");
    fs::write(&path, text).unwrap();
    let inherited = snapshot(&path);
    assert!(!inherited.contains("D:P") && inherited.contains(";ID;"));
    if protected {
        set_dacl(&path, PRIVATE);
        let restricted = snapshot(&path);
        assert!(restricted.contains("D:P") && !restricted.contains(";ID;"));
        assert!(restricted != inherited);
        (directory, path, restricted)
    } else {
        (directory, path, inherited)
    }
}

fn edit(path: &Path, old: &str, new: &str) {
    let arguments = Value::object([
        ("path", Value::string("synthetic.txt")),
        (
            "edits",
            Value::Array(vec![Value::object([
                ("old_text", Value::string(old)),
                ("new_text", Value::string(new)),
            ])]),
        ),
    ]);
    let result = files::edit(path.parent().unwrap(), &arguments).unwrap();
    assert_eq!(
        result.get("status"),
        Some(&Value::string("edited")),
        "{result:?}"
    );
    assert_eq!(result.get("applied"), Some(&Value::number(1)), "{result:?}");
}

#[test]
fn windows_acl_write_and_small_edit_keep_a_protected_dacl() {
    let (_directory, path, before) = fixture("old", true);
    let arguments = Value::object([
        ("path", Value::string("synthetic.txt")),
        ("content", Value::string("written")),
    ]);
    let result = files::write(path.parent().unwrap(), &arguments).unwrap();
    assert_eq!(
        result.get("status"),
        Some(&Value::string("replaced")),
        "{result:?}"
    );
    assert_eq!(result.get("bytes"), Some(&Value::number(7)), "{result:?}");
    assert!(snapshot(&path) == before);
    edit(&path, "written", "edited");
    assert!(snapshot(&path) == before);
    assert_eq!(fs::read_to_string(&path).unwrap(), "edited");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn windows_acl_streamed_edit_keeps_protected_and_inherited_dacls() {
    for protected in [true, false] {
        let prefix = "x".repeat(MAX_DIFF_BYTES);
        let (_directory, path, before) = fixture(&format!("{prefix}old"), protected);
        edit(&path, "old", "new");
        assert!(snapshot(&path) == before);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{prefix}new"));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
fn windows_acl_stage_is_restricted_before_writing_and_removed_on_acl_change() {
    let (_directory, path, before) = fixture("before", true);
    let text = b"synthetic edit";
    let mut stage = StagedFile::create(&path, true, text.len() as u64).unwrap();
    let temporary = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|entry| entry.file_name() != path.file_name())
        .unwrap();
    assert!(snapshot(&temporary) == before);
    stage.write_all(text).unwrap();
    stage.sync_all().unwrap();
    const ERROR_SHARING_VIOLATION: i32 = 32;
    assert_eq!(
        fs::File::open(temporary).unwrap_err().raw_os_error(),
        Some(ERROR_SHARING_VIOLATION)
    );
    set_dacl(&path, CHANGED);
    let changed = snapshot(&path);
    assert!(changed != before);
    let error = stage.commit().unwrap_err();
    assert!(error.to_string().contains("ACL changed"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "before");
    assert!(snapshot(&path) == changed);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn windows_acl_aborted_stream_discards_the_stage() {
    let (_directory, path, before) = fixture("before", true);
    let mut stage = StagedFile::create(&path, true, 128 * 1024).unwrap();
    stage.write_all(&[b'x'; 64 * 1024]).unwrap();
    drop(stage);
    assert_eq!(fs::read_to_string(&path).unwrap(), "before");
    assert!(snapshot(&path) == before);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn windows_acl_new_file_staging_does_not_replace_a_late_target() {
    let directory = Directory::new();
    let path = directory
        .path()
        .canonicalize()
        .unwrap()
        .join("synthetic.txt");
    let text = b"synthetic edit";
    let mut stage = StagedFile::create(&path, false, text.len() as u64).unwrap();
    stage.write_all(text).unwrap();
    stage.sync_all().unwrap();
    fs::write(&path, "late target").unwrap();
    set_dacl(&path, PRIVATE);
    let before = snapshot(&path);
    assert!(stage.commit().is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "late target");
    assert!(snapshot(&path) == before);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}
