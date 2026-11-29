use super::tests::shell;
use std::fs;

#[test]
fn captures_binary_output_and_releases_files_after_the_consumer() {
    let (directory, mut shell) = shell();
    let workspace = directory.path();
    let temporary = workspace.join("temporary files");
    fs::create_dir(&temporary).unwrap();
    shell
        .variables
        .set("JECODE_TMP", temporary.to_str().unwrap().to_owned());
    let binary = b"line\n\0\xff\n".repeat(160 * 1024);
    fs::write(workspace.join("binary"), &binary).unwrap();

    let script = "VALUE='suffix'; cat <(cat binary; printf '%s' \"$VALUE\"; exit 9) > result";
    assert_eq!(shell.run(script), 0);
    assert_eq!(
        fs::read(workspace.join("result")).unwrap(),
        [binary.as_slice(), b"suffix"].concat()
    );
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);

    assert_eq!(shell.run("false <(printf hidden)"), 1);
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
}

#[test]
fn background_consumer_owns_its_input_files() {
    let (directory, mut shell) = shell();
    let temporary = directory.path().join("tmp");
    fs::create_dir(&temporary).unwrap();
    shell
        .variables
        .set("JECODE_TMP", temporary.to_str().unwrap().to_owned());
    let script = "cat <(printf background) > result & wait";
    assert_eq!(shell.run(script), 0);
    assert_eq!(
        fs::read(directory.path().join("result")).unwrap(),
        b"background"
    );
    assert_eq!(fs::read_dir(temporary).unwrap().count(), 0);
}

#[test]
fn malformed_or_unsupported_substitution_fails_before_execution() {
    let (directory, mut shell) = shell();
    for script in [
        "touch marker; cat <(echo unclosed",
        "touch marker; cat <(echo >)",
        "touch marker; cat >(echo output)",
        "touch marker; cat <(echo input)suffix",
        "touch marker; cat < <(echo redirect)",
    ] {
        assert_eq!(shell.run(script), 2, "{script}");
        assert!(!directory.path().join("marker").exists(), "{script}");
    }
    let script = "cat < <(echo redirect)";
    let tokens = super::lexer::tokenize(script).unwrap();
    let Err(error) = super::parser::parse(script, &tokens) else {
        panic!("a redirection from an input process must not parse");
    };
    assert!(error.contains("pass <(command) as an argument"), "{error}");
}
