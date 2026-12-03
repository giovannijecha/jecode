use super::{Shell, tests};
use std::fs;

fn commands(expression: &str) -> [(&'static str, String); 2] {
    [
        ("test", format!("test {expression}")),
        ("[", format!("[ {expression} ]")),
    ]
}

fn assert_expression(shell: &mut Shell, expression: &str, expected: i32) {
    for (_, command) in commands(expression) {
        let status = shell.run(&format!("{command} 2> diagnostic"));
        let diagnostic = fs::read_to_string(shell.path("diagnostic")).unwrap();
        assert_eq!((status, diagnostic.as_str()), (expected, ""), "{command}");
    }
}

#[test]
fn compares_signed_decimal_integers() {
    let (_directory, mut shell) = tests::shell();
    // Statuses for left less than, equal to, and greater than right.
    for (op, statuses) in [
        ("-eq", [1, 0, 1]),
        ("-ne", [0, 1, 0]),
        ("-lt", [0, 1, 1]),
        ("-le", [0, 0, 1]),
        ("-gt", [1, 1, 0]),
        ("-ge", [1, 0, 0]),
    ] {
        for ((left, right), status) in [("-3", "+2"), ("+002", "2"), ("10", "2")]
            .into_iter()
            .zip(statuses)
        {
            assert_expression(&mut shell, &format!("{left} {op} {right}"), status);
        }
    }
    assert_expression(
        &mut shell,
        "-9223372036854775808 -lt +9223372036854775807",
        0,
    );
    assert_expression(&mut shell, "9223372036854775806 -ne 9223372036854775807", 0);
}

#[test]
fn diagnoses_invalid_integer_operands_on_either_side() {
    let (_directory, mut shell) = tests::shell();
    for value in [
        "text",
        "",
        "1.5",
        "0x1",
        "1+1",
        " 1",
        "9223372036854775808",
        "-9223372036854775809",
    ] {
        for expression in [format!("'{value}' -eq 1"), format!("1 -ne '{value}'")] {
            for (name, command) in commands(&expression) {
                assert_eq!(
                    shell.run(&format!("{command} 2> diagnostic")),
                    2,
                    "{command}"
                );
                assert_eq!(
                    fs::read_to_string(shell.path("diagnostic")).unwrap(),
                    format!("shell: {name}: {value:?}: expected a signed 64-bit decimal integer\n"),
                    "{command}"
                );
            }
        }
    }
}

#[test]
fn compares_the_previous_command_status() {
    let (_directory, mut shell) = tests::shell();
    for (previous, expression) in [
        ("false", "$? -eq 1"),
        ("true", "$? -eq 0"),
        ("(exit 7)", r#""$?" -eq 7"#),
    ] {
        for (_, command) in commands(expression) {
            assert_eq!(shell.run(&format!("{previous}\n{command}")), 0, "{command}");
        }
    }
}

#[test]
fn negates_expressions_with_a_leading_bang() {
    let (directory, mut shell) = tests::shell();
    fs::write(directory.path().join("file"), "fixture").unwrap();
    for (expression, status) in [
        ("!", 0),
        ("! ''", 0),
        ("! word", 1),
        ("! -f file", 1),
        ("! -e missing", 0),
        ("! 2 -gt 1", 1),
        ("! a = b", 0),
        ("! !", 1),
        ("! ! word", 0),
        // A binary operator takes precedence over a leading bang.
        ("! = !", 0),
        ("! != !", 1),
        ("! ! = !", 1),
    ] {
        assert_expression(&mut shell, expression, status);
    }
    let negations = "! ".repeat(128);
    assert_expression(&mut shell, &format!("{negations}-f file"), 0);
    assert_expression(&mut shell, &format!("! {negations}-f file"), 1);
}

#[test]
fn reports_malformed_expressions_with_status_two() {
    let (_directory, mut shell) = tests::shell();
    for (expression, detail) in [
        ("-x file", "-x: unsupported operator"),
        ("a -nt b", "-nt: unsupported operator"),
        ("! ! -s file", "-s: unsupported operator"),
        ("a = b -o c", "unsupported expression"),
    ] {
        for (name, command) in commands(expression) {
            assert_eq!(
                shell.run(&format!("{command} 2> diagnostic")),
                2,
                "{command}"
            );
            let diagnostic = fs::read_to_string(shell.path("diagnostic")).unwrap();
            let prefix = format!("shell: {name}: {detail}; supported: ");
            assert!(diagnostic.starts_with(&prefix), "{command}: {diagnostic}");
        }
    }
    assert_eq!(shell.run("[ 1 -eq 1 2> diagnostic"), 2);
    assert_eq!(
        fs::read_to_string(shell.path("diagnostic")).unwrap(),
        "shell: [: missing ]\n"
    );
    // A malformed test is not a false condition.
    assert_eq!(
        shell.run("[ x -eq 1 ] 2> diagnostic || echo \"status $?\" > result"),
        0
    );
    assert_eq!(
        fs::read_to_string(shell.path("result")).unwrap(),
        "status 2\n"
    );
}

#[test]
fn still_supports_empty_string_and_path_expressions() {
    let (directory, mut shell) = tests::shell();
    fs::write(directory.path().join("file"), "fixture").unwrap();
    for (expression, status) in [
        ("", 1),
        ("''", 1),
        ("word", 0),
        ("-n word", 0),
        ("-z ''", 0),
        ("7 = +007", 1),
        ("word == word", 0),
        ("+007 != 7", 0),
        ("-e file", 0),
        ("-e missing", 1),
        ("-f file", 0),
        ("-f .", 1),
        ("-d .", 0),
        ("-d file", 1),
    ] {
        assert_expression(&mut shell, expression, status);
    }
}
