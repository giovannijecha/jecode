use super::tests::shell;
use super::*;

fn read(directory: &crate::test_support::Directory, name: &str) -> String {
    fs::read_to_string(directory.path().join(name)).unwrap()
}

#[test]
fn head_can_exclude_final_lines_from_files_and_standard_input() {
    let (directory, mut shell) = shell();
    let input = b"\xff\r\nsecond\nlast";
    fs::write(directory.path().join("input"), input).unwrap();
    assert_eq!(shell.run("head -n -2 input > from_file"), 0);
    assert_eq!(shell.run("head -n-2 < input > from_stdin"), 0);
    assert_eq!(shell.run("cat input | head -n -2 > from_pipe"), 0);
    for name in ["from_file", "from_stdin", "from_pipe"] {
        assert_eq!(fs::read(directory.path().join(name)).unwrap(), b"\xff\r\n");
    }
    assert_eq!(shell.run("head -n -0 input > all"), 0);
    assert_eq!(fs::read(directory.path().join("all")).unwrap(), input);
    assert_eq!(shell.run("head -n -9 input > none"), 0);
    assert_eq!(read(&directory, "none"), "");
    assert_eq!(shell.run("head -n -+2 input"), 1);
}

#[test]
fn head_uses_the_last_count_option_with_the_correct_units() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("input"), b"\xff\r\nsecond\nlast").unwrap();
    assert_eq!(shell.run("head -c1 -n -2 input > lines"), 0);
    assert_eq!(
        fs::read(directory.path().join("lines")).unwrap(),
        b"\xff\r\n"
    );
    assert_eq!(shell.run("head -n-2 -c 1 input > bytes"), 0);
    assert_eq!(fs::read(directory.path().join("bytes")).unwrap(), b"\xff");
    assert_eq!(shell.run("head -c -2 input"), 1);
}

#[test]
fn head_and_tail_select_lines_from_files_and_pipes() {
    let (directory, mut shell) = shell();
    let script = "seq 1 20 > numbers; \
        head -n 3 numbers > h3; head -2 numbers > h2; head numbers > h10; \
        tail -n 2 numbers > t2; tail -3 numbers > t3; tail -n +19 numbers > from19; \
        seq 1 5 | head -n2 > piped_head; seq 1 5 | tail -n 1 > piped_tail; \
        printf 'x\\ny' | tail -n 1 > unterminated; \
        head -n 1 numbers numbers > headers; head -n 0 numbers > none";
    assert_eq!(shell.run(script), 0);
    assert_eq!(read(&directory, "h3"), "1\n2\n3\n");
    assert_eq!(read(&directory, "h2"), "1\n2\n");
    assert_eq!(read(&directory, "h10").lines().count(), 10);
    assert_eq!(read(&directory, "t2"), "19\n20\n");
    assert_eq!(read(&directory, "t3"), "18\n19\n20\n");
    assert_eq!(read(&directory, "from19"), "19\n20\n");
    assert_eq!(read(&directory, "piped_head"), "1\n2\n");
    assert_eq!(read(&directory, "piped_tail"), "5\n");
    assert_eq!(read(&directory, "unterminated"), "y");
    assert_eq!(
        read(&directory, "headers"),
        "==> numbers <==\n1\n\n==> numbers <==\n1\n"
    );
    assert_eq!(read(&directory, "none"), "");
    assert_eq!(shell.run("tail -f numbers"), 1);
}

#[test]
fn head_selects_bytes_from_files_and_standard_input() {
    let (directory, mut shell) = shell();
    let bytes = b"\0\xffX\nYZ";
    fs::write(directory.path().join("sample"), bytes).unwrap();
    for (command, expected) in [
        ("head -c 3 sample", &bytes[..3]),
        ("cat sample | head -c4", &bytes[..4]),
        ("head -c 0 sample", &bytes[..0]),
        ("head -c 100 sample", &bytes[..]),
    ] {
        assert_eq!(shell.run(&format!("{command} > output")), 0);
        assert_eq!(fs::read(directory.path().join("output")).unwrap(), expected);
    }
    assert_eq!(shell.run("head -c -1 sample 2> errors"), 1);
    assert!(read(&directory, "errors").contains("invalid byte count"));
}

#[test]
fn head_leaves_a_redirected_file_after_its_bytes() {
    let (directory, mut shell) = shell();
    fs::write(directory.path().join("sample"), b"ab\ncde").unwrap();
    assert_eq!(shell.run("(head -c 2 > first; cat > rest) < sample"), 0);
    assert_eq!(read(&directory, "first"), "ab");
    assert_eq!(read(&directory, "rest"), "\ncde");
}

#[test]
fn head_and_tail_report_a_missing_file_and_go_on() {
    let (directory, mut shell) = shell();
    let script = "seq 1 2 > f; \
        head -n1 f missing f > head_out 2> head_err; echo \"$?\" > head_status; \
        tail -n1 missing f > tail_out 2> tail_err; echo \"$?\" > tail_status; \
        head -n1 missing > alone 2> alone_err; echo \"$?\" > alone_status";
    assert_eq!(shell.run(script), 0);
    assert_eq!(
        read(&directory, "head_out"),
        "==> f <==\n1\n\n==> f <==\n1\n"
    );
    assert!(read(&directory, "head_err").contains("head: missing:"));
    assert_eq!(read(&directory, "head_status"), "1\n");
    assert_eq!(read(&directory, "tail_out"), "==> f <==\n2\n");
    assert!(read(&directory, "tail_err").contains("tail: missing:"));
    assert_eq!(read(&directory, "tail_status"), "1\n");
    assert_eq!(read(&directory, "alone"), "");
    assert!(read(&directory, "alone_err").contains("missing"));
    assert_eq!(read(&directory, "alone_status"), "1\n");
}

#[test]
fn head_leaves_a_redirected_file_after_its_lines() {
    let (directory, mut shell) = shell();
    let script = "seq 1 3 > f; (head -n1; cat) < f > rest; \
        (head -n1; head -n1; cat) < f > steps; (head -n0; cat) < f > none; \
        (tail -n1; cat) < f > all_read";
    assert_eq!(shell.run(script), 0);
    assert_eq!(read(&directory, "rest"), "1\n2\n3\n");
    assert_eq!(read(&directory, "steps"), "1\n2\n3\n");
    assert_eq!(read(&directory, "none"), "1\n2\n3\n");
    assert_eq!(read(&directory, "all_read"), "3\n");
}
