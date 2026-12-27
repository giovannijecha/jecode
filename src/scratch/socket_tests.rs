use super::*;
use crate::{sessions::Store, test_support::Directory, tools::Tools};
use std::os::unix::net::UnixListener;

const CHILD: &str = "scratch::socket_tests::bind_socket_fixture";
const SOCKET: &str = "a-programs-unix-control.sock";

#[test]
#[ignore = "owned subprocess fixture; launched through the bash tool"]
fn bind_socket_fixture() {
    let area = PathBuf::from(std::env::var_os("JECODE_TMP").unwrap());
    let temporary = std::env::temp_dir();
    assert!(area.join(MARKER).is_file());
    assert_eq!(fs::canonicalize(&temporary).unwrap(), area);
    let socket = temporary.join(SOCKET);
    let peer = UnixListener::bind(&socket)
        .unwrap_or_else(|error| panic!("Unix socket bind failed: {error}"));
    drop(peer);
    fs::remove_file(socket).unwrap();
    fs::write(temporary.join("created.txt"), b"same session").unwrap();
    println!("socket directory: {}", temporary.display());
}

#[test]
fn both_command_modes_can_bind_a_socket_with_a_long_session_home() {
    let directory = Directory::new();
    let project = Directory::new();
    let home = directory.path().join("long-".repeat(18));
    let area = Store::new(home, project.path())
        .unwrap()
        .temporary_area("123-1-0")
        .unwrap();
    let root = area.ensure().unwrap();
    assert!(root.join(SOCKET).as_os_str().as_encoded_bytes().len() >= 108);
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_output(
        directory.path().join("output"),
        crate::redact::Redactor::empty(),
    );
    tools.configure_temporary(area);
    let executable = std::env::current_exe().unwrap();
    let argv = ["--ignored", "--exact", CHILD, "--nocapture"];
    let mut shortcut = None;
    for arguments in [
        Value::object([
            ("executable", Value::string(executable.to_string_lossy())),
            ("args", Value::Array(argv.map(Value::string).into())),
        ]),
        Value::object([
            (
                "env",
                Value::object([(
                    "SOCKET_FIXTURE",
                    Value::string(executable.to_string_lossy()),
                )]),
            ),
            (
                "command",
                Value::string(format!("\"$SOCKET_FIXTURE\" {}", argv.join(" "))),
            ),
        ]),
    ] {
        let result = tools.execute("bash", &arguments.encode());
        assert_eq!(
            result.get("exit_code"),
            Some(&Value::number(0)),
            "{result:?}"
        );
        let short = result
            .get("stdout")
            .and_then(Value::as_str)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("socket directory: "))
            .unwrap();
        assert_ne!(Path::new(short), root);
        assert_eq!(fs::canonicalize(short).unwrap(), root);
        assert!(
            shortcut
                .as_deref()
                .is_none_or(|previous| previous == Path::new(short))
        );
        shortcut = Some(PathBuf::from(short));
    }
    let shortcut = shortcut.unwrap();
    let alias = shortcut.join("created.txt");
    let page = tools
        .execute_in(
            crate::mode::Mode::Inspect,
            "read",
            &Value::object([("path", Value::string(alias.to_string_lossy()))]).encode(),
            &crate::cancel::Cancellation::default(),
        )
        .result;
    assert!(
        page.get("content")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("same session")),
        "{page:?}"
    );
    drop(tools);
    assert!(fs::symlink_metadata(shortcut).is_err());
    assert_eq!(fs::read(root.join("created.txt")).unwrap(), b"same session");
}
