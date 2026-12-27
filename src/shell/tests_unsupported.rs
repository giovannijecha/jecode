use super::tests::shell;
use super::*;

fn run(shell: &mut Shell, script: &str) -> (i32, String) {
    let diagnostic = shell.cwd.join("diagnostic");
    let io = Io {
        stdin: Source::Null,
        stdout: Sink::Null,
        stderr: Sink::File(fs::File::create(&diagnostic).unwrap()),
    };
    let status = shell.run_script(script, &io);
    drop(io);
    (status, fs::read_to_string(diagnostic).unwrap())
}

fn rejected_before_execution(script: &str, expected: &str) {
    let (directory, mut shell) = shell();
    let (status, error) = run(&mut shell, &format!("touch before\n{script}\ntouch after"));
    assert_eq!(
        (
            status,
            directory.path().join("before").exists(),
            directory.path().join("after").exists(),
        ),
        (2, false, false),
        "{script}: {error}"
    );
    assert!(error.contains(expected), "{script}: {error}");
    assert!(
        error.contains("Script stopped before command execution."),
        "{error}"
    );
}

#[test]
fn unsupported_braced_parameter_forms_stop_prior_commands() {
    for expansion in [
        "${NAME:+alternative}",
        "${NAME:=value}",
        "${NAME:?message}",
        "${NAME%pattern}",
        "${!NAME}",
        "${#NAME}",
        "${NAME[0]}",
        "${1}",
        "${BAD.NAME-fallback}",
    ] {
        rejected_before_execution(
            &format!("echo \"{expansion}\""),
            "unsupported parameter expansion",
        );
    }
}

#[test]
fn braced_variables_and_literal_defaults_keep_their_values() {
    let (directory, mut shell) = shell();
    shell.variables = Variables::default();
    let script = r#"_VALUE8=ready
        EMPTY=
        printf '%s\n' "${_VALUE8}" "${EMPTY-fallback}" "${EMPTY:-fallback}" \
            "${UNSET-first:-second}" "${UNSET:-two words}" "${UNSET:-}" \
            '${NAME%pattern}' "\${NAME:+alternative}" > result"#;
    assert_eq!(run(&mut shell, script), (0, String::new()));
    assert_eq!(
        fs::read_to_string(directory.path().join("result")).unwrap(),
        "ready\n\nfallback\nfirst:-second\ntwo words\n\n${NAME%pattern}\n${NAME:+alternative}\n"
    );
}

#[test]
fn arithmetic_expansion_is_rejected_at_each_nesting_level() {
    for script in [
        "echo $((1 + 2))",
        "echo $(())",
        r#"echo "$(echo "$(echo $((1)))")""#,
        "cat <(echo $((1)))",
        "cat <<EOF\n\"$((1))\"\nEOF",
    ] {
        rejected_before_execution(script, "arithmetic expansion");
    }
}

#[test]
fn file_read_shortcut_is_rejected_at_each_nesting_level() {
    for script in [
        "echo $(<input)",
        r#"echo "$( < "input file" )""#,
        r#"echo "$(echo "$(<input)")""#,
        "cat <<EOF\n$(<input)\nEOF",
    ] {
        rejected_before_execution(script, "read a file with $(<");
    }
    rejected_before_execution(
        "cat <<EOF\n$(echo \"${NAME:=value}\")\nEOF",
        "unsupported parameter expansion",
    );
}

#[test]
fn excessive_shell_nesting_stops_before_execution() {
    rejected_before_execution(&"{ ".repeat(1024), "nested too deeply");
    rejected_before_execution(&"if ".repeat(1024), "nested too deeply");
    rejected_before_execution(
        &format!("{}{})", "$(".repeat(MAX_NESTING), "{ ".repeat(1024)),
        "nested too deeply",
    );
    rejected_before_execution(&"$(".repeat(1024), "nested too deeply");
    rejected_before_execution(&"cat <(".repeat(1024), "nested too deeply");
    assert!(lexer::tokenize(&"echo $(echo ok);".repeat(1024)).is_ok());
}

#[test]
fn supported_substitutions_keep_nested_quotes_and_heredocs() {
    let (directory, mut shell) = shell();
    let script = r#"printf data > input
        printf '%s\n' "$(printf '%s' "$(printf '%s' "inner)")")" > nested
        printf '%s\n' "$(cat <input)" "$( (printf grouped) )" > commands
        cat <<'EOF' > literal
'$((1))' $(<input) ${NAME:=value}
EOF
        cat <<EOF > expanded
plain ! continue \$((1)) \$(<input)
$(cat <<'INNER'
text ) $((1))
INNER)
EOF"#;
    assert_eq!(run(&mut shell, script), (0, String::new()));
    for (name, expected) in [
        ("nested", "inner)\n"),
        ("commands", "data\ngrouped\n"),
        ("literal", "'$((1))' $(<input) ${NAME:=value}\n"),
        (
            "expanded",
            "plain ! continue $((1)) $(<input)\ntext ) $((1))\n",
        ),
    ] {
        assert_eq!(
            fs::read_to_string(directory.path().join(name)).unwrap(),
            expected
        );
    }
}

#[test]
fn bare_negation_and_continue_are_rejected_in_command_position() {
    for (script, expected) in [
        ("! true", "pipeline negation"),
        ("true && ! false", "pipeline negation"),
        ("true | ! false", "pipeline negation"),
        ("if ! false; then :; fi", "pipeline negation"),
        ("for i in one; do continue; done", "continue"),
        ("LABEL=$LABEL > unused continue 2", "continue"),
        ("cat <(continue)", "continue"),
        ("echo $(true; ! false)", "pipeline negation"),
    ] {
        rejected_before_execution(script, expected);
    }
}

#[test]
fn negation_and_continue_are_not_reserved_as_data() {
    let (directory, mut shell) = shell();
    let script = r#"test ! -e absent && [ ! -e absent ] && echo ! continue '! true' > literal
        for value in ! continue; do echo "$value"; done > values
        echo ok > !"#;
    assert_eq!(run(&mut shell, script), (0, String::new()));
    for (name, data) in [
        ("literal", "! continue ! true\n"),
        ("values", "!\ncontinue\n"),
        ("!", "ok\n"),
    ] {
        assert_eq!(
            fs::read_to_string(directory.path().join(name)).unwrap(),
            data
        );
    }
    for script in [
        "'!' true",
        r"\! true",
        "'continue' 2",
        "!word true",
        "{ '}' text; }",
    ] {
        let tokens = lexer::tokenize(script).unwrap();
        assert!(parse(script, &tokens).is_ok(), "{script}");
    }
}

#[test]
fn statically_invalid_set_stops_the_entire_parsed_script() {
    for script in [
        "set -euo pipefail",
        "set +u",
        "set -e extra",
        "set +e -e",
        "set ''",
        "set \"$OPTION\" extra",
        "set -u \"$@\"",
        "set <(echo hello)",
        "LABEL=$LABEL > unused 'set' -u",
        "if false; then set -u; fi",
        "cat <<EOF\n$(set -e extra)\nEOF",
    ] {
        rejected_before_execution(script, "set: expected at most one option (-e or +e)");
    }
}

#[test]
fn dynamically_invalid_set_aborts_even_if_a_failure_would_be_handled() {
    for script in [
        "OPTION=-u; set \"$OPTION\" || touch handled",
        "COMMAND=set; \"$COMMAND\" -e extra || touch handled",
        "OPTION=-u; if set \"$OPTION\"; then touch handled; fi",
        "OPTION=-u; set \"$OPTION\" > missing/redirect",
        "OPTION=-u; set \"$OPTION\" > redirected",
    ] {
        let (directory, mut shell) = shell();
        let (status, error) = run(&mut shell, &format!("touch before; {script}; touch after"));
        assert_eq!(status, 2, "{script}: {error}");
        assert!(
            error.contains("set: expected at most one option (-e or +e)"),
            "{error}"
        );
        assert!(directory.path().join("before").is_file());
        for name in ["handled", "redirected", "after"] {
            assert!(!directory.path().join(name).exists(), "{script}: {name}");
        }
    }
}

#[test]
fn invalid_set_in_separately_executed_scripts_stops_that_scope() {
    let (directory, mut shell) = shell();
    let script = r#"OPTION=-u
        (set "$OPTION"; touch in_subshell) || touch caught
        set "$OPTION" > background_redirect &
        wait || touch waited
        bash -c 'touch in_script; set -u; touch after_invalid' || touch caller"#;
    let (status, error) = run(&mut shell, script);
    assert_eq!(status, 0, "{error}");
    assert_eq!(
        error
            .matches("set: expected at most one option (-e or +e)")
            .count(),
        3,
        "{error}"
    );
    for name in ["caught", "waited", "caller"] {
        assert!(directory.path().join(name).is_file(), "{name}");
    }
    for name in [
        "in_subshell",
        "background_redirect",
        "in_script",
        "after_invalid",
    ] {
        assert!(!directory.path().join(name).exists(), "{name}");
    }
}

#[test]
fn valid_set_options_keep_error_handling_and_allow_expansion() {
    let (directory, mut shell) = shell();
    shell.positional = vec!["-e".into()];
    let script = r#"set
        LABEL=$MISSING set "$@"
        false || touch handled
        OPTION=+e
        'set' "$OPTION"
        false
        touch resumed
        set '-e'
        false
        touch after"#;
    assert_eq!(run(&mut shell, script), (1, String::new()));
    assert!(directory.path().join("handled").is_file());
    assert!(directory.path().join("resumed").is_file());
    assert!(!directory.path().join("after").exists());
}
