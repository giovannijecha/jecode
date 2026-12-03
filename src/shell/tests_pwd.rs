use super::*;
use crate::test_support::Directory;

#[test]
fn pwd_tracks_startup_and_cd_and_reaches_external_children() {
    let fixture = Directory::new();
    let start = fixture.path().join("start directory");
    let stale = fixture.path().join("stale directory");
    let child = start.join("src with spaces");
    fs::create_dir(&stale).unwrap();
    fs::create_dir_all(&child).unwrap();
    fs::write(start.join("main.rs"), "startup fixture").unwrap();
    fs::write(child.join("main.rs"), "child fixture").unwrap();

    // Run the fixture directly, not through another Jecode shell that would
    // initialize PWD itself and mask a missing or stale value in the child.
    let check = r#"
        test -n "$PWD"
        test "$PWD" = "$(pwd)"
        test -f "$PWD/main.rs"
        test "$(cat "$PWD/main.rs")" = "$(cat main.rs)"
        JECODE_EXPECTED_PWD="$PWD" "$JECODE_PWD_PROBE" --ignored --exact shell::tests_pwd::child_reads_pwd --nocapture
    "#;
    let script = format!(
        r#"set -e
        test "$(cat main.rs)" = 'startup fixture'
        {check}
        cd 'src with spaces'
        test "$(cat main.rs)" = 'child fixture'
        {check}
        before="$PWD"
        if cd missing 2>/dev/null; then exit 6; fi
        if cd main.rs 2>/dev/null; then exit 7; fi
        test "$PWD" = "$before"
        test "$(pwd)" = "$before"

        PWD=manually-assigned
        if PWD=temporary cd missing 2>/dev/null; then exit 8; fi
        test "$PWD" = manually-assigned
        PWD=temporary cd .
        test "$PWD" = "$before"
        "#,
    );
    for inherited in [None, Some(&stale)] {
        let mut shell = command(&script).unwrap();
        shell
            .current_dir(&start)
            .env("JECODE_PWD_PROBE", std::env::current_exe().unwrap());
        if let Some(inherited) = inherited {
            shell.env("PWD", inherited);
        } else {
            shell.env_remove("PWD");
        }
        let output = shell.output().unwrap();
        assert!(
            output.status.success(),
            "inherited {inherited:?}: {output:?}"
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout.matches("external PWD verified").count(),
            2,
            "{stdout}"
        );
    }
}

#[test]
fn script_builtins_start_with_their_actual_directory() {
    // Start from the canonical directory, as a launched shell or `cd` does,
    // so `$(pwd)` in a child interpreter spells it the same way.
    let fixture = Directory::new();
    let mut shell = Shell::from_environment(fixture.path().canonicalize().unwrap());
    fs::write(
        fixture.path().join("check.sh"),
        r#"test "$PWD" = "$1" && test "$(pwd)" = "$1" && test -f "$PWD/check.sh""#,
    )
    .unwrap();

    let script = r#"set -e
        actual="$PWD"
        PWD=temporary sh check.sh "$actual"
        PWD=manually-assigned
        bash check.sh "$actual"
        test "$PWD" = manually-assigned
    "#;
    assert_eq!(shell.run(script), 0);
}

#[test]
#[ignore = "owned subprocess fixture; launched by the PWD test"]
fn child_reads_pwd() {
    let expected = std::env::var_os("JECODE_EXPECTED_PWD").unwrap();
    let pwd = std::env::var_os("PWD").unwrap();
    assert_eq!(pwd, expected);
    assert_eq!(
        Path::new(&pwd).canonicalize().unwrap(),
        std::env::current_dir().unwrap().canonicalize().unwrap()
    );
    println!("external PWD verified");
}

#[cfg(windows)]
#[test]
fn ordinary_windows_directories_use_plain_drive_and_unc_syntax() {
    for (canonical, ordinary) in [
        (r"\\?\C:\", r"C:\"),
        (r"\\?\C:\path with spaces\src", r"C:\path with spaces\src"),
        (r"\\?\UNC\server\share", r"\\server\share"),
        (
            r"\\?\UNC\server\share\path with spaces",
            r"\\server\share\path with spaces",
        ),
    ] {
        assert_eq!(directory::display(Path::new(canonical)), ordinary);
    }
}

#[cfg(windows)]
#[test]
fn windows_directories_that_need_verbatim_spelling_keep_it() {
    for path in [
        r"\\?\Volume{11234567-89ab-cdef-0123-456789abcdef}\src",
        r"\\?\C:\trailing space \src",
        r"\\?\C:\trailing.dot.\src",
        r"\\?\C:\NUL.txt\src",
        r"\\?\C:\lpt²\src",
        r"\\?\C:\parent\\src",
        r"\\?\UNC\server\share\src.",
    ] {
        assert_eq!(directory::display(Path::new(path)), path);
    }

    // A non-BMP character takes two units. A current directory needs room
    // for its trailing backslash and the NUL within MAX_PATH.
    let ordinary = format!(r"C:\{}\{}", "d".repeat(200), "🧭".repeat(27));
    assert_eq!(ordinary.encode_utf16().count(), 258);
    let short = format!(r"\\?\{ordinary}");
    let long = format!("{short}x");
    assert_eq!(directory::display(Path::new(&short)), ordinary.as_str());
    assert_eq!(directory::display(Path::new(&long)), long.as_str());
}

#[cfg(windows)]
#[test]
fn cd_into_a_long_windows_path_keeps_the_canonical_directory_usable() {
    let (fixture, mut shell) = tests::shell();
    let nested = format!("{}/{}", "a".repeat(145), "b".repeat(145));
    let target = fixture.path().join(&nested);
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("main.rs"), "long path fixture").unwrap();
    let canonical = target.canonicalize().unwrap();

    assert_eq!(
        shell.run(&format!(
            r#"cd '{nested}' && test -f main.rs && test -f "$PWD"'\main.rs' && pwd > reported"#,
        )),
        0
    );
    assert_eq!(shell.cwd, canonical);
    assert_eq!(shell.variables.get("PWD"), canonical.to_str());
    assert_eq!(
        fs::read_to_string(target.join("reported")).unwrap(),
        format!("{}\n", canonical.display())
    );
}
