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
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mark-launch") {
        std::fs::write("launched", b"started").unwrap();
        return;
    }
    if args.first().map(String::as_str) == Some("big-output") {
        let line = "0123456789abcdef".repeat(64);
        for index in 0..20 {
            println!("line-{index:02}:{line}");
        }
        return;
    }
    println!("args={args:?}");
    println!("cwd={}", std::env::current_dir().unwrap().display());
    println!("probe={:?}", std::env::var("JECODE_EXEC_PROBE").ok());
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
        Context {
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
        let (built, label) = build_command(directory.path(), None, &arguments).unwrap();
        assert_eq!(label, expected);
        assert_eq!(label, crate::events::target("execute", &arguments));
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
fn rejects_retired_shell_and_tty_fields_before_launch() {
    let root = Directory::new();
    let tools = crate::tools::Tools::new(root.path()).unwrap();
    let executable = Value::string(fixture().to_string_lossy()).encode();
    for options in [
        r#""command":"echo hi""#,
        r#""tty":true"#,
        r#""cols":80"#,
        r#""stdin":"hello""#,
        r#""timeout_seconds":5"#,
        r#""output_limit_bytes":1024"#,
        r#""notify":{"prefix":"GO"}"#,
    ] {
        let result = tools.execute(
            "execute",
            &format!(r#"{{"executable":{executable},"args":["mark-launch"],{options}}}"#),
        );
        assert!(!root.path().join("launched").exists(), "{result:?}");
        assert!(result.get("error").is_some(), "{result:?}");
    }
}

#[test]
fn rejects_nul_and_non_string_environment_values() {
    let root = Directory::new();
    let home = Directory::new();
    let store = crate::sessions::Store::new(home.path().to_owned(), root.path()).unwrap();
    let mut tools = crate::tools::Tools::new(root.path()).unwrap();
    tools.configure_temporary(store.temporary_area("123-45-6").unwrap());
    let result = tools.execute(
        "execute",
        r#"{"executable":"unused","env":{"TEMP":"before\u0000after"}}"#,
    );
    assert_eq!(
        result.get("error").and_then(Value::as_str),
        Some("env.TEMP must not contain NUL characters")
    );
    let result = tools.execute("execute", r#"{"executable":"unused","env":{"FOO":null}}"#);
    assert_eq!(
        result.get("error").and_then(Value::as_str),
        Some("env.FOO must be a string")
    );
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
    assert!(result.is_err());
}

#[test]
fn passes_exact_arguments_cwd_and_environment_without_a_shell() {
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
        (
            "env",
            Value::object([
                ("JECODE_EXEC_PROBE", Value::string("kept")),
                ("OPENROUTER_API_KEY", Value::string("fixture-only")),
            ]),
        ),
    ]);
    let result = run(directory.path(), &arguments).unwrap();
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some("completed")
    );
    assert_eq!(
        result.get("root_exit_code").and_then(Value::as_usize),
        Some(0)
    );
    let stdout = result
        .get("stdout")
        .and_then(|s| s.get("head"))
        .and_then(Value::as_str)
        .unwrap();
    assert!(stdout.contains(&format!("args={args:?}")), "{stdout}");
    let actual_cwd = stdout
        .lines()
        .find_map(|line| line.strip_prefix("cwd="))
        .unwrap();
    assert_eq!(
        Path::new(actual_cwd).canonicalize().unwrap(),
        child.canonicalize().unwrap()
    );
    assert!(stdout.contains("probe=Some(\"kept\")"), "{stdout}");
    assert!(stdout.contains("provider=synthetic"), "{stdout}");
    let stderr = result
        .get("stderr")
        .and_then(|s| s.get("head"))
        .and_then(Value::as_str)
        .unwrap();
    assert_eq!(stderr, "fixture stderr\n");
}

#[test]
fn resolves_standalone_tmp_words_in_args_and_cwd() {
    let directory = Directory::new();
    let home = Directory::new();
    let store = crate::sessions::Store::new(home.path().to_owned(), directory.path()).unwrap();
    let area = store.temporary_area("123-45-6").unwrap();
    let outputs = Store::new(directory.path().join("logs"), Redactor::empty());
    let processes = Registry::default();
    let result = execute(
        Context {
            root: directory.path(),
            outputs: &outputs,
            temporary: Some(&area),
            processes: &processes,
        },
        &Value::object([
            ("executable", Value::string(fixture().to_string_lossy())),
            (
                "args",
                Value::Array(vec![
                    Value::string("tmp:probe.txt"),
                    Value::string("prefix=tmp:not-expanded"),
                ]),
            ),
            ("cwd", Value::string("tmp:")),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some("completed")
    );
    let stdout = result
        .get("stdout")
        .and_then(|s| s.get("head"))
        .and_then(Value::as_str)
        .unwrap();
    let tmp_root = area.ensure().unwrap();
    let resolved = crate::disk::plain(&tmp_root.join("probe.txt"));
    assert!(stdout.contains(&format!("{resolved:?}")), "{stdout}");
    assert!(stdout.contains("prefix=tmp:not-expanded"), "{stdout}");
}

#[cfg(windows)]
#[test]
fn execute_does_not_invoke_a_shell_for_windows_batch_files() {
    let directory = Directory::new();
    let root = directory.path();
    for name in ["fixture.CmD", r".\fixture.bat"] {
        std::fs::write(root.join(name), "@echo started > launched\r\n").unwrap();
        let result = run(
            root,
            &Value::object([
                ("executable", Value::string(name)),
                (
                    "env",
                    Value::object([("PATH", Value::string(root.to_string_lossy()))]),
                ),
            ]),
        );
        assert!(!root.join("launched").exists(), "{result:?}");
        assert!(result.unwrap_err().contains("not native executables"));
    }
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
    assert_eq!(
        result.get("root_exit_code").and_then(Value::as_usize),
        Some(0)
    );
    assert!(
        result
            .get("stdout")
            .and_then(|s| s.get("head"))
            .and_then(Value::as_str)
            .unwrap()
            .contains("provider=unset")
    );
}

#[test]
fn oversized_output_returns_head_tail_omitted_bytes_and_reference() {
    let directory = Directory::new();
    let result = run(
        directory.path(),
        &Value::object([
            ("executable", Value::string(fixture().to_string_lossy())),
            ("args", Value::Array(vec![Value::string("big-output")])),
        ]),
    )
    .unwrap();
    let stdout = result.get("stdout").unwrap();
    let head = stdout.get("head").and_then(Value::as_str).unwrap();
    let tail = stdout.get("tail").and_then(Value::as_str).unwrap();
    let omitted = stdout
        .get("omitted_bytes")
        .and_then(Value::as_usize)
        .unwrap();
    let stored = stdout
        .get("stored_bytes")
        .and_then(Value::as_usize)
        .unwrap();
    assert!(head.starts_with("line-00:"));
    assert!(tail.contains("line-19:"));
    assert!(omitted > 0);
    assert!(head.len() + tail.len() <= 8192);
    assert_eq!(head.len() + tail.len() + omitted, stored);
    assert!(
        stdout
            .get("reference")
            .and_then(Value::as_str)
            .unwrap()
            .starts_with("output:")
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
    let (built, _) = build_command(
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
