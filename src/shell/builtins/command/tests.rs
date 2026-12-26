use crate::shell::tests::shell;
use std::fs;

#[test]
fn lookup_reports_builtins_and_fails_quietly_for_missing_names() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    assert_eq!(
        shell.run("command -v missing-fixture-tool printf command > found"),
        0
    );
    assert_eq!(
        fs::read_to_string(root.join("found")).unwrap(),
        "printf\ncommand\n"
    );
    assert_eq!(
        shell.run("command -v missing-fixture-tool > absent 2> errors && touch unexpected"),
        1
    );
    assert_eq!(fs::read(root.join("absent")).unwrap(), b"");
    assert_eq!(fs::read(root.join("errors")).unwrap(), b"");
    assert!(!root.join("unexpected").exists());
}

#[cfg(unix)]
#[test]
fn lookup_uses_the_active_path_and_skips_nonexecutable_files() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, mut shell) = shell();
    let root = directory.path();
    for folder in ["first", "second"] {
        fs::create_dir(root.join(folder)).unwrap();
        fs::write(
            root.join(folder).join("fixture-tool"),
            "#!/bin/sh\nprintf ran\n",
        )
        .unwrap();
    }
    let executable = root.join("second/fixture-tool");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        shell.run("PATH=first:second command -v fixture-tool ./first/fixture-tool > found"),
        0
    );
    assert_eq!(
        fs::read_to_string(root.join("found")).unwrap(),
        format!("{}\n", executable.display())
    );
    assert_eq!(shell.run("PATH=first:second fixture-tool > ran"), 0);
    assert_eq!(fs::read_to_string(root.join("ran")).unwrap(), "ran");
}

#[cfg(unix)]
#[test]
fn lookup_uses_the_callers_execute_access_without_starting_candidates() {
    use std::os::unix::fs::PermissionsExt;
    if crate::native::effective_user_id().unwrap() == 0 {
        return; // Root can execute a file with any execute bit set.
    }
    let directory = crate::test_support::Directory::new();
    let root = directory.path();
    for (folder, mode) in [("denied", 0o041), ("allowed", 0o700)] {
        fs::create_dir(root.join(folder)).unwrap();
        let file = root.join(folder).join("fixture");
        fs::write(&file, format!("#!/bin/sh\necho {folder} >> ran\n")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }
    let run = |source| {
        std::process::Command::new(crate::shell::executable().unwrap())
            .args(["-c", source])
            .current_dir(root)
            .output()
            .unwrap()
    };
    for source in [
        "command -v ./denied/fixture",
        "PATH=denied command -v fixture",
    ] {
        let output = run(source);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
    }
    let output = run("PATH=denied:allowed command -v fixture allowed/fixture");
    let expected = root.join("allowed/fixture");
    assert_eq!(
        output.stdout,
        format!("{0}\n{0}\n", expected.display()).as_bytes()
    );
    assert!(!root.join("ran").exists());
    assert!(!run("./denied/fixture").status.success());
    assert!(run("PATH=denied:allowed fixture").status.success());
    assert_eq!(fs::read(root.join("ran")).unwrap(), b"allowed\n");
}

#[cfg(windows)]
#[test]
fn lookup_finds_exe_and_explicit_cmd_without_running_them() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    let bin = root.join("bin folder");
    fs::create_dir(&bin).unwrap();
    let exe = bin.join("fixture-tool.exe");
    let script = bin.join("fixture-tool.cmd");
    fs::write(&exe, b"lookup fixture").unwrap();
    fs::write(&script, b"echo changed>unexpected\r\n").unwrap();
    shell
        .variables
        .set("PATH", bin.to_string_lossy().into_owned());
    assert_eq!(
        shell.run("command -v fixture-tool fixture-tool.cmd > found"),
        0
    );
    assert_eq!(
        fs::read_to_string(root.join("found")).unwrap(),
        format!(
            "{}\n{}\n",
            std::path::absolute(exe).unwrap().display(),
            std::path::absolute(script).unwrap().display()
        )
    );
    assert!(!root.join("unexpected").exists());
    assert_eq!(shell.run("PATH= command -v cmd > system-command"), 0);
    assert!(
        fs::read_to_string(root.join("system-command"))
            .unwrap()
            .trim()
            .ends_with("cmd.exe")
    );
    assert_eq!(shell.run("PATH= cmd /d /c echo reached > launched"), 0);
    assert_eq!(
        fs::read_to_string(root.join("launched")).unwrap().trim(),
        "reached"
    );
}
