use super::*;
use crate::test_support::Directory;

#[test]
fn import_protects_attachment_storage_before_copying_bytes() {
    let home = Directory::new();
    let parent = home.path().join("shared-parent");
    fs::create_dir(&parent).unwrap();
    make_permissive(&parent);
    let directory = parent.join("attachments");
    fs::create_dir(&directory).unwrap();
    #[cfg(unix)]
    make_permissive(&directory);
    let pool = Pool::new(directory.clone());

    struct Probe<'a> {
        directory: &'a Path,
        input: &'a [u8],
    }
    impl Read for Probe<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.input.is_empty() {
                // The original has been opened, but no data has been read
                // from the source yet. Check the stage, not just its end state.
                let mut entries = fs::read_dir(self.directory).unwrap();
                let folder = entries.next().unwrap().unwrap().path();
                assert!(entries.next().is_none());
                assert_private(&[self.directory, &folder, &folder.join("synthetic.txt")]);
            }
            self.input.read(buf)
        }
    }
    let bytes = b"private fixture bytes";
    let attachment = pool
        .store(
            "synthetic.txt",
            &mut Probe {
                directory: &directory,
                input: bytes,
            },
            Some(parent.join("source.txt")),
            &Cancellation::default(),
            false,
        )
        .unwrap();
    let stored = pool.load(&attachment.id).unwrap();
    let metadata = directory.join(format!("{}.json", attachment.id));
    // Derived views and records both use the same staged writer. Exercise
    // it without relying on an optional image converter.
    let view = pool.view_path(&attachment.id, "png");
    write_new(&view, b"synthetic derived view").unwrap();
    assert_private(&[&stored.path, &metadata, &view]);
    assert_eq!(fs::read(stored.path).unwrap(), bytes);
    assert_eq!(fs::read(view).unwrap(), b"synthetic derived view");
}

#[cfg(unix)]
fn make_permissive(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn assert_private(paths: &[&Path]) {
    use std::os::unix::fs::PermissionsExt;
    for path in paths {
        let bits = fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(bits & 0o077, 0, "{path:?} has mode {:o}", bits & 0o777);
    }
}

#[cfg(windows)]
fn acl_script(paths: &[&Path], script: &str) {
    let paths = paths
        .iter()
        .map(|path| crate::disk::plain(path))
        .collect::<Vec<_>>()
        .join("\n");
    let output = crate::native::powershell()
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .env("JECODE_TEST_ATTACHMENT_ACL_PATHS", paths)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
fn make_permissive(path: &Path) {
    // The inherited read grant is to a synthetic SID, not a local account.
    acl_script(
        &[path],
        r#"
$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetSecurityDescriptorSddlForm("D:P(A;OICI;FA;;;$sid)(A;OICI;GR;;;S-1-5-21-1-2-3-4242)", 'Access')
[IO.Directory]::SetAccessControl($env:JECODE_TEST_ATTACHMENT_ACL_PATHS, $acl)
"#,
    );
}

#[cfg(windows)]
fn assert_private(paths: &[&Path]) {
    acl_script(
        paths,
        r#"
$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
foreach ($path in ($env:JECODE_TEST_ATTACHMENT_ACL_PATHS -split "`n")) {
    $acl = if ([IO.Directory]::Exists($path)) {
        [IO.Directory]::GetAccessControl($path)
    } else {
        [IO.File]::GetAccessControl($path)
    }
    $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
    if (-not $rules.Count -or ($rules | Where-Object { $_.IdentityReference.Value -ne $sid })) {
        throw "Attachment storage ACL is not restricted to the current user: $path"
    }
}
"#,
    );
}
