use super::*;
use crate::output::Store;
use crate::redact::Redactor;
use crate::test_support::Directory;
use crate::tools::processes::Registry;
use std::path::Path;
use std::sync::OnceLock;

fn fixture() -> &'static Path {
    static FIXTURE: OnceLock<(Directory, std::path::PathBuf)> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let directory = Directory::new();
            let source = directory.path().join("exec_fixture.rs");
            std::fs::write(
                &source,
                r#"
use std::io::Read;
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mark-launch") {
        std::fs::write("launched", b"started").unwrap();
        return;
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    println!("args={args:?}");
    println!("stdin={input:?}");
    println!("cwd={}", std::env::current_dir().unwrap().display());
    println!("probe={:?}", std::env::var("JECODE_EXEC_PROBE").ok());
    println!("removed={:?}", std::env::var("JECODE_EXEC_REMOVED").ok());
    let provider = match std::env::var("OPENROUTER_API_KEY") {
        Err(_) => "unset",
        Ok(value) if value == "fixture-only" => "synthetic",
        Ok(_) => "other",
    };
    println!("provider={provider}");
    eprintln!("fixture stderr");
}
"#,
            )
            .unwrap();
            let executable = directory
                .path()
                .join(format!("exec_fixture{}", std::env::consts::EXE_SUFFIX));
            let mut compiler =
                Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
            compiler
                .arg(&source)
                .args(["--edition=2024", "-o"])
                .arg(&executable);
            if let Some(linker) = std::env::var_os("CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER")
            {
                let mut option = std::ffi::OsString::from("linker=");
                option.push(linker);
                compiler.arg("-C").arg(option);
            }
            let status = compiler
                .status()
                .expect("rustc must compile the original test fixture");
            assert!(status.success());
            (directory, executable)
        })
        .1
        .as_path()
}

fn run(root: &Path, arguments: &Value) -> Result<Value, String> {
    let outputs = Store::new(root.join("logs"), Redactor::empty());
    let processes = Registry::default();
    execute(
        shell::Context {
            root,
            outputs: &outputs,
            temporary: None,
            processes: &processes,
        },
        arguments,
        &Cancellation::default(),
    )
}

#[test]
fn command_label_matches_the_event_target_and_exact_arguments() {
    let directory = Directory::new();
    for (arguments, expected) in [
        (
            Value::object([("executable", Value::string("tool"))]),
            "tool",
        ),
        (
            Value::object([
                ("executable", Value::string("tool")),
                (
                    "args",
                    Value::Array(vec![
                        Value::string("a b"),
                        Value::string("\"quoted\""),
                        Value::string(""),
                    ]),
                ),
            ]),
            "tool [\"a b\",\"\\\"quoted\\\"\",\"\"]",
        ),
    ] {
        let (built, _, label) = command(directory.path(), None, &arguments).unwrap();
        assert_eq!(label, expected);
        assert_eq!(label, crate::events::target("exec", &arguments));
        let expected_args: Vec<_> = arguments
            .get("args")
            .and_then(Value::as_array)
            .unwrap_or(&[])
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        assert_eq!(
            built
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>(),
            expected_args
        );
    }
}

#[test]
fn full_rejects_any_persistent_key_before_logged_or_terminal_exec() {
    let directory = Directory::new();
    let home = Directory::new();
    let store = crate::sessions::Store::new(home.path().to_owned(), directory.path()).unwrap();
    let area = store.temporary_area("123-45-6").unwrap();
    let temporary = area.path().to_owned();
    let mut tools = crate::tools::Tools::new(directory.path()).unwrap();
    tools.configure_temporary(area);
    let command = Value::object([
        ("executable", Value::string(fixture().to_string_lossy())),
        ("args", Value::Array(vec![Value::string("mark-launch")])),
    ]);
    let marker = directory.path().join("launched");
    for tty in [false, true] {
        for value in [
            Value::Bool(true),
            Value::Bool(false),
            Value::string("true"),
            Value::Null,
        ] {
            let mut arguments = command.clone();
            if let Value::Object(fields) = &mut arguments {
                fields.insert("persistent".into(), value);
                if tty {
                    fields.insert("tty".into(), Value::Bool(true));
                }
            }
            let result = tools
                .execute_in(
                    crate::mode::Mode::Full,
                    "bash",
                    &arguments.encode(),
                    &Cancellation::default(),
                )
                .result;
            let error = result
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                error.contains("persistent") && error.contains("nothing was launched"),
                "{arguments:?}: {result:?}"
            );
            assert!(result.get("process_id").is_none());
            assert!(!marker.exists(), "{arguments:?} started the fixture");
        }
    }
    let shell = tools.execute("bash", r#"{"command":"touch launched","persistent":false}"#);
    assert!(
        shell
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|e| e.contains("persistent"))
    );
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    assert_eq!(listed.get("processes"), Some(&Value::Array(vec![])));
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    assert!(
        !temporary.exists(),
        "rejected exec created its temporary area"
    );

    // Without the retired key the same command must actually reach the fixture.
    let result = tools.execute("bash", &command.encode());
    assert_eq!(
        result.get("exit_code"),
        Some(&Value::number(0)),
        "{result:?}"
    );
    assert!(marker.exists());
}

#[test]
fn bash_rejects_terminal_dimensions_without_a_terminal_before_launch() {
    let root = Directory::new();
    let tools = crate::tools::Tools::new(root.path()).unwrap();
    let executable = Value::string(fixture().to_string_lossy()).encode();
    for options in [r#""cols":80"#, r#""tty":false,"rows":24"#] {
        let result = tools.execute(
            "bash",
            &format!(r#"{{"executable":{executable},"args":["mark-launch"],{options}}}"#),
        );
        assert!(!root.path().join("launched").exists(), "{result:?}");
        assert!(
            result
                .get("error")
                .and_then(Value::as_str)
                .unwrap()
                .contains("tty")
        );
    }
}

#[test]
fn bash_rejects_nul_environment_values_in_both_modes() {
    let root = Directory::new();
    let home = Directory::new();
    let store = crate::sessions::Store::new(home.path().to_owned(), root.path()).unwrap();
    let mut tools = crate::tools::Tools::new(root.path()).unwrap();
    tools.configure_temporary(store.temporary_area("123-45-6").unwrap());
    // Session temporary paths must not overwrite invalid input before validation.
    for mode in [r#""command":"touch launched""#, r#""executable":"unused""#] {
        let result = tools.execute(
            "bash",
            &format!(r#"{{{mode},"env":{{"TEMP":"before\u0000after"}}}}"#),
        );
        assert_eq!(
            result.get("error").and_then(Value::as_str),
            Some("env.TEMP must not contain NUL characters")
        );
    }
}

#[test]
fn nul_in_an_argument_is_rejected_without_launching_the_target() {
    let root = Directory::new();
    let result = run(
        root.path(),
        &Value::object([
            ("executable", Value::string(fixture().to_string_lossy())),
            ("args", Value::Array(vec![Value::string("before\0after")])),
        ]),
    );
    assert!(
        result.is_err(),
        "NUL argument was silently accepted: {result:?}"
    );
}

#[test]
fn passes_exact_arguments_stdin_cwd_and_environment_without_a_shell() {
    let directory = Directory::new();
    let child = directory.path().join("child");
    std::fs::create_dir(&child).unwrap();
    let executable = fixture().to_string_lossy().into_owned();
    let args = vec![
        "",
        "a b",
        "\"quote\"",
        "üñîçødé",
        "$(echo nope); & | *",
        r"C:\Users\me\check dir\run.ps1",
        r"\\server\share\check dir\run.ps1",
        r"C:\Users\me\check dir\",
        r#"C:\Users\me\"quoted" dir\\"#,
    ];
    let arguments = Value::object([
        ("executable", Value::string(executable)),
        (
            "args",
            Value::Array(args.iter().map(|arg| Value::string(*arg)).collect()),
        ),
        ("cwd", Value::string("child")),
        ("stdin", Value::string("input\nü")),
        (
            "env",
            Value::object([
                ("JECODE_EXEC_PROBE", Value::string("kept")),
                ("JECODE_EXEC_REMOVED", Value::Null),
                ("OPENROUTER_API_KEY", Value::string("fixture-only")),
            ]),
        ),
    ]);
    let result = run(directory.path(), &arguments).unwrap();
    let stdout = result.get("stdout").and_then(Value::as_str).unwrap();
    assert!(stdout.contains(&format!("args={args:?}")), "{stdout}");
    assert!(stdout.contains("stdin=\"input\\nü\""), "{stdout}");
    let actual_cwd = stdout
        .lines()
        .find_map(|line| line.strip_prefix("cwd="))
        .unwrap();
    assert_eq!(
        Path::new(actual_cwd).canonicalize().unwrap(),
        child.canonicalize().unwrap()
    );
    assert!(stdout.contains("probe=Some(\"kept\")"), "{stdout}");
    assert!(stdout.contains("removed=None"), "{stdout}");
    assert!(stdout.contains("provider=synthetic"), "{stdout}");
    assert_eq!(
        result.get("stderr").and_then(Value::as_str),
        Some("fixture stderr\n")
    );
    assert_eq!(result.get("exit_code").and_then(Value::as_usize), Some(0));
}

#[test]
fn resolves_relative_executable_against_requested_cwd() {
    let directory = Directory::new();
    let child = directory.path().join("child");
    std::fs::create_dir(&child).unwrap();
    let executable = child.join(format!("exec_fixture{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(fixture(), &executable).unwrap();
    let result = run(
        directory.path(),
        &Value::object([
            (
                "executable",
                Value::string(format!(
                    ".{}{}",
                    std::path::MAIN_SEPARATOR,
                    executable.file_name().unwrap().to_string_lossy()
                )),
            ),
            ("cwd", Value::string("child")),
        ]),
    )
    .unwrap();
    assert_eq!(result.get("exit_code").and_then(Value::as_usize), Some(0));
    assert!(
        result
            .get("stdout")
            .and_then(Value::as_str)
            .unwrap()
            .contains("provider=unset")
    );
}

#[test]
fn rejects_invalid_shapes_and_strips_only_inherited_credentials() {
    let directory = Directory::new();
    let root = directory.path();
    for (arguments, error) in [
        (
            Value::object([("executable", Value::string(""))]),
            "executable must not be empty",
        ),
        (
            Value::object([
                ("executable", Value::string("fixture")),
                ("args", Value::Array(vec![Value::number(1)])),
            ]),
            "args must contain only strings",
        ),
        (
            Value::object([
                ("executable", Value::string("fixture")),
                ("cwd", Value::string("missing")),
            ]),
            "Invalid cwd",
        ),
        (
            Value::object([
                ("executable", Value::string("fixture")),
                ("stdin", Value::number(1)),
            ]),
            "stdin must be a string",
        ),
    ] {
        assert!(command(root, None, &arguments).unwrap_err().contains(error));
    }
    let (built, _, _) = command(
        root,
        None,
        &Value::object([("executable", Value::string("fixture"))]),
    )
    .unwrap();
    assert!(
        built
            .get_envs()
            .any(|(name, value)| name == "OPENROUTER_API_KEY" && value.is_none())
    );
}

#[test]
fn session_temporary_environment_is_consistent_on_every_platform() {
    let directory = Directory::new();
    let area = crate::scratch::Area::new(
        directory.path(),
        directory.path().join("tmp"),
        directory.path().to_path_buf(),
        "123-1-0",
    )
    .unwrap();
    let (built, _, _) = command(
        directory.path(),
        Some(&area),
        &Value::object([("executable", Value::string("fixture"))]),
    )
    .unwrap();
    let env: Vec<_> = built.get_envs().collect();
    for key in ["JECODE_TMP", "TMPDIR", "TEMP", "TMP"] {
        assert!(
            env.iter()
                .any(|(name, value)| *name == key && value.is_some())
        );
    }
}

#[test]
fn background_exec_receives_stdin_until_eof_and_preserves_saved_output() {
    let directory = Directory::new();
    let outputs = Store::new(directory.path().join("logs"), Redactor::empty());
    let processes = Registry::default();
    let input = "line one\nline two";
    let result = execute(
        shell::Context {
            root: directory.path(),
            outputs: &outputs,
            temporary: None,
            processes: &processes,
        },
        &Value::object([
            ("executable", Value::string(fixture().to_string_lossy())),
            ("stdin", Value::string(input)),
            ("wait_ms", Value::number(0)),
            ("timeout_seconds", Value::number(15)),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    let id = result.get("process_id").and_then(Value::as_str).unwrap();
    let completed = processes
        .execute(
            &Value::object([
                ("action", Value::string("poll")),
                ("process_id", Value::string(id)),
                ("wait_ms", Value::number(15_000)),
            ]),
            &Cancellation::default(),
            &crate::redact::Redactor::empty(),
        )
        .unwrap();
    assert_eq!(
        completed.get("status").and_then(Value::as_str),
        Some("exited"),
        "{completed:?}"
    );
    assert_eq!(
        completed.get("exit_code").and_then(Value::as_usize),
        Some(0)
    );
    let stdout = format!(
        "{}{}",
        result.get("stdout").and_then(Value::as_str).unwrap_or(""),
        completed
            .get("stdout")
            .and_then(Value::as_str)
            .unwrap_or("")
    );
    assert!(stdout.contains(&format!("stdin={input:?}")), "{stdout}");
    let stderr = format!(
        "{}{}",
        result.get("stderr").and_then(Value::as_str).unwrap_or(""),
        completed
            .get("stderr")
            .and_then(Value::as_str)
            .unwrap_or("")
    );
    assert!(stderr.contains("fixture stderr"), "{stderr}");
}
