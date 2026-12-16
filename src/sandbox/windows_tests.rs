use super::*;
use crate::cancel::Cancellation;
use crate::test_support::{Directory, sandbox as probe};
use std::time::Duration;

#[test]
fn listing_roots_are_canonical_and_leave_granted_roots_alone() {
    let project = Directory::new();
    let mut policy = Policy::for_command(Level::Workspace, project.path(), None, None)
        .unwrap()
        .unwrap();
    // A working folder at a drive root and a manager home at another: a
    // listing entry would replace their grants.
    policy.write = vec![PathBuf::from(r"\\?\D:\")];
    policy.read = vec![PathBuf::from(r"\\?\E:\")];
    // PATH and manager variables may spell paths with forward slashes.
    policy.node_paths = vec![
        PathBuf::from("C:/Tools/node"),
        PathBuf::from("c:/Other/node"),
        PathBuf::from("//server/share/node"),
        PathBuf::from("d:/node"),
        PathBuf::from(r"e:\node"),
    ];
    assert_eq!(
        policy.enumerable_roots(),
        [PathBuf::from(r"C:\"), PathBuf::from(r"\\server\share\")]
    );
}

#[test]
fn workspace_lists_drive_roots_only_for_installed_node() {
    let root = Directory::new();
    let outside = Directory::new();
    let runtime = Directory::new();
    let allowed = root.path().join("allowed.txt");
    let private = outside.path().join("private.txt");
    let escaped = outside.path().join("escaped.txt");
    std::fs::write(&allowed, "allowed").unwrap();
    std::fs::write(&private, "private").unwrap();
    std::fs::write(runtime.path().join("node.exe"), "").unwrap();
    let fixture = probe::executable(root.path());
    let run = |node: bool| {
        let mut policy = Policy::for_command(Level::Workspace, root.path(), None, None)
            .unwrap()
            .unwrap();
        if node {
            let search = runtime.path().as_os_str().to_os_string();
            policy
                .allow_node_tools_from(|name| (name == "PATH").then(|| search.clone()), None)
                .unwrap();
        }
        let mut command = Command::new(&fixture);
        command
            .current_dir(root.path())
            .env(probe::ROLE, "listing")
            .env(probe::ALLOWED, &allowed)
            .env(probe::PRIVATE, &private)
            .env(probe::ESCAPED, &escaped);
        apply(&mut command, Some(&policy)).unwrap();
        let output = crate::process::run_observed(
            &mut command,
            None,
            Duration::from_secs(5),
            1 << 16,
            &Cancellation::default(),
            None,
            &mut |_| Ok(()),
        )
        .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(output.exit_code, Some(0), "{stdout}");
        stdout
    };
    let expect = |output: &str, expected: &[&str]| {
        for line in expected {
            assert!(output.lines().any(|actual| actual == *line), "{output}");
        }
    };
    // Some Windows builds show any confined process the drive root's own
    // metadata, others only a listable root, so only listings are compared.
    // Outside file metadata stays private without Node.
    expect(
        &run(false),
        &[
            "ROOT_LIST:PermissionDenied",
            "OUTSIDE_LIST:PermissionDenied",
            "PRIVATE_METADATA:PermissionDenied",
            "READ:PermissionDenied",
            "WRITE:PermissionDenied",
        ],
    );
    // Node.js stats the drive root while resolving every script path. Only
    // an installed runtime lists drive roots; contents and writes stay denied.
    expect(
        &run(true),
        &[
            "ROOT_LIST:ok",
            "ROOT_METADATA:ok",
            "OUTSIDE_LIST:ok",
            "READ:PermissionDenied",
            "WRITE:PermissionDenied",
        ],
    );
    assert!(!escaped.exists());
}
