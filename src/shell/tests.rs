use super::*;
use crate::test_support::Directory;

pub(super) fn shell() -> (Directory, Shell) {
    let directory = Directory::new();
    let mut shell = Shell::new().unwrap();
    shell.cwd = directory.path().to_path_buf();
    (directory, shell)
}

#[test]
fn quotes_variables_conditionals_and_redirection() {
    let (directory, mut shell) = shell();
    assert_eq!(
        shell.run("A='two words'; false || printf '%s' \"$A\" > out; true && cat out > copy"),
        0
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("copy")).unwrap(),
        "two words"
    );
}

#[test]
fn pipeline_and_working_directory() {
    let (directory, mut shell) = shell();
    assert_eq!(
        shell.run("mkdir sub; printf 'payload' | cat > sub/data; cd sub; pwd > where"),
        0
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("sub/data")).unwrap(),
        "payload"
    );
    assert!(
        fs::read_to_string(directory.path().join("sub/where"))
            .unwrap()
            .contains("sub")
    );
}

#[test]
fn long_listing_distinguishes_file_metadata_and_treats_dashes_as_operands() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    let first = root.join("-executable");
    let second = root.join("regular");
    fs::write(&first, "x").unwrap();
    fs::write(&second, "abc").unwrap();
    #[cfg(unix)]
    let (first_mode, second_mode) = {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&first, fs::Permissions::from_mode(0o111)).unwrap();
        fs::set_permissions(&second, fs::Permissions::from_mode(0o644)).unwrap();
        ("mode=0111", "mode=0644")
    };
    #[cfg(not(unix))]
    let (first_mode, second_mode, original) = {
        let original = fs::metadata(&first).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&first, readonly).unwrap();
        ("readonly=true", "readonly=false", original)
    };

    let status = shell.run("ls -al -- -executable regular > long.txt");
    #[cfg(not(unix))]
    fs::set_permissions(&first, original).unwrap();
    assert_eq!(status, 0);
    assert_eq!(
        fs::read_to_string(root.join("long.txt")).unwrap(),
        format!("file\t{first_mode}\t1\t-executable\nfile\t{second_mode}\t3\tregular\n")
    );
    assert_eq!(shell.run("ls regular > names.txt"), 0);
    assert_eq!(
        fs::read_to_string(root.join("names.txt")).unwrap(),
        "regular\n"
    );
    fs::create_dir(root.join("listing")).unwrap();
    fs::rename(&second, root.join("listing/regular")).unwrap();
    assert_eq!(shell.run("ls -la listing > directory.txt"), 0);
    assert_eq!(
        fs::read_to_string(root.join("directory.txt")).unwrap(),
        format!("file\t{second_mode}\t3\tregular\n")
    );
    assert_eq!(shell.run("ls -lah listing > human.txt"), 0);
    assert_eq!(
        fs::read_to_string(root.join("human.txt")).unwrap(),
        format!("file\t{second_mode}\t3\tregular\n")
    );
}

#[test]
fn cp_copies_multiple_recursive_sources_and_reaches_the_next_command() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    fs::create_dir(root.join("saved")).unwrap();
    for source in ["include", "src", "tests"] {
        fs::create_dir(root.join(source)).unwrap();
        fs::write(root.join(source).join("marker"), source).unwrap();
    }
    assert_eq!(
        shell.run("cp -r include src tests saved/ && printf reached > done"),
        0
    );
    for source in ["include", "src", "tests"] {
        assert_eq!(
            fs::read_to_string(root.join("saved").join(source).join("marker")).unwrap(),
            source
        );
        assert!(root.join(source).join("marker").is_file());
    }
    assert_eq!(fs::read_to_string(root.join("done")).unwrap(), "reached");
    let script = "mkdir grouped && cp -Rf include src grouped/ && \
        cp -rf include short && cp -a src archive && cp --recursive tests long";
    assert_eq!(shell.run(script), 0);
    for copy in ["grouped/include", "grouped/src", "short", "archive", "long"] {
        assert!(root.join(copy).join("marker").is_file(), "{copy}");
    }
}

#[test]
fn cp_preserves_the_sources_and_continues_after_a_file_error() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    fs::create_dir(root.join("saved")).unwrap();
    fs::write(root.join("entry"), "preserve").unwrap();
    fs::write(root.join("-literal"), "copy").unwrap();
    fs::hard_link(root.join("entry"), root.join("saved/entry")).unwrap();
    assert_eq!(shell.run("cp -- entry -literal saved/ 2> errors"), 1);
    assert_eq!(fs::read(root.join("entry")).unwrap(), b"preserve");
    assert_eq!(fs::read(root.join("saved/entry")).unwrap(), b"preserve");
    assert_eq!(fs::read(root.join("saved/-literal")).unwrap(), b"copy");
    assert!(
        fs::read_to_string(root.join("errors"))
            .unwrap()
            .contains("cp: entry:")
    );
    assert_eq!(shell.run("cp -- entry -literal missing"), 1);
    assert!(!root.join("missing").exists());
}

#[test]
fn mv_moves_multiple_sources_into_an_existing_directory() {
    let (directory, mut shell) = shell();
    let path = directory.path();
    fs::create_dir(path.join("build")).unwrap();
    fs::write(path.join("Proof.v"), b"proof").unwrap();
    fs::write(path.join("Proof.glob"), b"compiled").unwrap();
    fs::write(path.join("build/Proof.glob"), b"previous").unwrap();
    assert_eq!(shell.run("mv Proof.v Proof.glob build/"), 0);
    assert!(!path.join("Proof.v").exists());
    assert!(!path.join("Proof.glob").exists());
    assert_eq!(fs::read(path.join("build/Proof.v")).unwrap(), b"proof");
    assert_eq!(
        fs::read(path.join("build/Proof.glob")).unwrap(),
        b"compiled"
    );
    fs::write(path.join("-literal.v"), b"literal").unwrap();
    fs::write(path.join("More.v"), b"more").unwrap();
    assert_eq!(shell.run("mv -f -- -literal.v More.v build/"), 0);
    assert_eq!(fs::read(path.join("build/-literal.v")).unwrap(), b"literal");
    assert_eq!(fs::read(path.join("build/More.v")).unwrap(), b"more");
}

#[test]
fn mv_validates_the_directory_and_target_names_before_moving() {
    let (directory, mut shell) = shell();
    let path = directory.path();
    for folder in ["first", "second", "build"] {
        fs::create_dir(path.join(folder)).unwrap();
    }
    fs::write(path.join("first/Proof.v"), b"first").unwrap();
    let second = if cfg!(windows) {
        "second/proof.V"
    } else {
        "second/Proof.v"
    };
    fs::write(path.join(second), b"second").unwrap();
    fs::write(path.join("target"), b"unchanged").unwrap();
    assert_eq!(shell.run(&format!("mv first/Proof.v {second} target")), 1);
    assert_eq!(shell.run(&format!("mv first/Proof.v {second} build/")), 1);
    assert_eq!(fs::read(path.join("first/Proof.v")).unwrap(), b"first");
    assert_eq!(fs::read(path.join(second)).unwrap(), b"second");
    assert_eq!(fs::read(path.join("target")).unwrap(), b"unchanged");
    assert_eq!(path.join("build").read_dir().unwrap().count(), 0);
}

#[test]
fn mv_reports_a_missing_source_and_moves_the_other_sources() {
    let (directory, mut shell) = shell();
    let path = directory.path();
    fs::create_dir(path.join("build")).unwrap();
    fs::write(path.join("Proof.v"), b"proof").unwrap();
    assert_eq!(shell.run("mv missing.v Proof.v build/ 2> errors"), 1);
    assert!(
        fs::read_to_string(path.join("errors"))
            .unwrap()
            .contains("mv: missing.v:")
    );
    assert_eq!(fs::read(path.join("build/Proof.v")).unwrap(), b"proof");
    assert!(!path.join("Proof.v").exists());
}

#[test]
fn cat_numbers_each_file_read_by_a_loop() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("first.txt"), b"one\n\nlast").unwrap();
    fs::write(directory.path().join("second.txt"), b"other\n").unwrap();
    assert_eq!(
        shell.run("for file in *.txt; do cat -n \"$file\" > \"${file}.numbered\"; done"),
        0
    );
    assert_eq!(
        fs::read(directory.path().join("first.txt.numbered")).unwrap(),
        b"     1\tone\n     2\t\n     3\tlast"
    );
    assert_eq!(
        fs::read(directory.path().join("second.txt.numbered")).unwrap(),
        b"     1\tother\n"
    );
}

#[test]
fn cat_numbering_preserves_bytes_and_continues_across_inputs() {
    let (directory, mut shell) = shell();
    let long_line = vec![b'x'; 32 * 1024];
    let first = [b"one\n".as_slice(), &long_line].concat();
    fs::write(directory.path().join("first"), first).unwrap();
    fs::write(directory.path().join("-n"), b" line\n\xff\r\n").unwrap();
    assert_eq!(shell.run("cat first --number -- -n > joined"), 0);
    let expected = [
        b"     1\tone\n     2\t".as_slice(),
        &long_line,
        b" line\n     3\t\xff\r\n",
    ]
    .concat();
    assert_eq!(fs::read(directory.path().join("joined")).unwrap(), expected);
    assert_eq!(shell.run("cat -- -n > literal"), 0);
    assert_eq!(
        fs::read(directory.path().join("literal")).unwrap(),
        b" line\n\xff\r\n"
    );
    assert_eq!(shell.run("printf 'a\\nb\\n' | cat -n > piped"), 0);
    assert_eq!(
        fs::read(directory.path().join("piped")).unwrap(),
        b"     1\ta\n     2\tb\n"
    );
}

#[test]
fn long_listing_with_directory_flag_describes_the_operands() {
    let (directory, mut shell) = shell();
    let root = directory.path();
    let operands = ["project", "-package"];
    let expected: String = operands
        .iter()
        .map(|name| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("entry"), "x").unwrap();
            let metadata = fs::symlink_metadata(path).unwrap();
            let permissions = metadata.permissions();
            #[cfg(unix)]
            let attribute = {
                use std::os::unix::fs::PermissionsExt;
                format!("mode={:04o}", permissions.mode() & 0o7777)
            };
            #[cfg(not(unix))]
            let attribute = format!("readonly={}", permissions.readonly());
            format!("directory\t{attribute}\t{}\t{name}\n", metadata.len())
        })
        .collect();

    for flags in ["-ld", "-dl", "-l --directory"] {
        assert_eq!(
            shell.run(&format!("ls {flags} -- project -package > long.txt")),
            0
        );
        assert_eq!(fs::read_to_string(root.join("long.txt")).unwrap(), expected);
    }
    assert_eq!(shell.run("ls -d > self.txt"), 0);
    assert_eq!(fs::read_to_string(root.join("self.txt")).unwrap(), ".\n");
}

#[test]
fn unsupported_operators_fail_before_mutating_files() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("touch made; echo `pwd`"), 2);
    assert!(!directory.path().join("made").exists());
}

#[test]
fn external_command_receives_literal_argv() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("cargo --version > version"), 0);
    assert!(
        fs::read_to_string(directory.path().join("version"))
            .unwrap()
            .starts_with("cargo ")
    );
}

#[test]
fn large_pipeline_streams_between_owned_stages() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("printf '%500000s' x | wc -c > count"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("count")).unwrap(),
        "500000\n"
    );
}

#[test]
fn wc_counts_lines_in_files_and_standard_input() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("first.rs"), b"one\ntwo\nlast").unwrap();
    fs::write(directory.path().join("second.rs"), b"three\n").unwrap();
    assert_eq!(shell.run("wc -l *.rs > lines"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("lines")).unwrap(),
        "2 first.rs\n1 second.rs\n3 total\n"
    );
    assert_eq!(shell.run("printf 'a\\nb\\n' | wc -l > piped"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("piped")).unwrap(),
        "2\n"
    );
    assert_eq!(shell.run("wc -c first.rs > bytes"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("bytes")).unwrap(),
        "12 first.rs\n"
    );
    assert_eq!(shell.run("wc -l < second.rs > redirected"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("redirected")).unwrap(),
        "1\n"
    );
}

#[test]
fn wc_takes_its_option_after_a_file_until_a_separator() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("first"), b"one\ntwo\n").unwrap();
    fs::write(directory.path().join("-l"), b"three\n").unwrap();
    assert_eq!(shell.run("wc first -l > after"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("after")).unwrap(),
        "2 first\n"
    );
    assert_eq!(shell.run("wc -l -- -l > literal"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("literal")).unwrap(),
        "1 -l\n"
    );
}

#[test]
fn wc_consumes_standard_input_once_across_named_operands() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("printf 'one\\ntwo\\n' | wc -l - - > counts"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("counts")).unwrap(),
        "2 -\n0 -\n2 total\n"
    );
}

#[test]
fn wc_reports_missing_files_and_counts_remaining_files() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("first"), b"one\n").unwrap();
    fs::write(directory.path().join("last"), b"two\n").unwrap();
    assert_eq!(shell.run("wc -l first missing last > counts 2> errors"), 1);
    assert_eq!(
        fs::read_to_string(directory.path().join("counts")).unwrap(),
        "1 first\n1 last\n2 total\n"
    );
    assert!(
        fs::read_to_string(directory.path().join("errors"))
            .unwrap()
            .contains("wc: missing:")
    );
}

#[test]
fn text_pipeline_deletes_newlines_without_an_installed_utility() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("seq 0 3 | tr -d '\\n' > joined"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("joined")).unwrap(),
        "0123"
    );
}

#[test]
fn conditional_failures_do_not_trigger_set_e() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("set -e; false || printf passed > status"), 0);
    assert_eq!(
        fs::read_to_string(directory.path().join("status")).unwrap(),
        "passed"
    );
}

#[test]
fn loops_and_sequence_work_after_prior_commands() {
    let (directory, mut shell) = shell();
    assert_eq!(shell.run("printf start > marker; while false; do touch never; done; until true; do touch never; done; seq 1 3 > numbers"), 0);
    assert!(!directory.path().join("never").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("numbers")).unwrap(),
        "1\n2\n3\n"
    );
}

#[test]
fn background_subshell_and_wait_complete() {
    let (directory, mut shell) = shell();
    assert_eq!(
        shell.run("(sleep 0.01; printf complete > marker) & wait"),
        0
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("marker")).unwrap(),
        "complete"
    );
}

#[test]
fn command_substitution_creates_unique_temporary_file() {
    let (directory, mut shell) = shell();
    shell
        .variables
        .set("TMPDIR", directory.path().to_string_lossy().into_owned());
    assert_eq!(
        shell
            .run("created=$(mktemp \"$TMPDIR/check.XXXXXXXXXX\"); printf '%s' \"$created\" > name"),
        0
    );
    let path = fs::read_to_string(directory.path().join("name")).unwrap();
    assert!(Path::new(&path).is_file());
}

#[test]
fn owned_shell_ignores_installed_shell_paths() {
    let (directory, _) = shell();
    let script = "printf '%s' 'owned'; test -e marker || touch marker";
    let baseline = command(script)
        .unwrap()
        .current_dir(directory.path())
        .output()
        .unwrap();
    let isolated = command(script)
        .unwrap()
        .current_dir(directory.path())
        .env("PATH", "")
        .env("JECODE_BASH", directory.path().join("missing-bash"))
        .output()
        .unwrap();
    assert_eq!(baseline.status.code(), Some(0));
    assert_eq!(isolated.status.code(), baseline.status.code());
    assert_eq!(isolated.stdout, baseline.stdout);
    assert_eq!(isolated.stderr, baseline.stderr);
}

#[test]
fn profile_flags_in_script_arguments_are_preserved() {
    let output = Command::new(executable().unwrap())
        .args([
            "--noprofile",
            "--norc",
            "-c",
            "printf '%s' \"$1\"",
            "fixture",
            "--norc",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"--norc");
}
