use super::*;
use crate::test_support::Directory;
use std::path::Path;

fn named(tools: &Tools, name: &str, arguments: Value) -> Vec<String> {
    tools
        .addressed_paths(name, &arguments.encode())
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

fn path(value: &str) -> Value {
    Value::object([("path", Value::string(value))])
}

#[test]
fn file_tools_keep_each_address_even_when_its_path_is_missing() {
    let directory = Directory::new();
    let tools = Tools::new(directory.path()).unwrap();
    assert_eq!(
        named(&tools, "read", path("web/src/app.ts")),
        ["web/src/app.ts"]
    );
    assert_eq!(named(&tools, "list", path("api")), ["api"]);
    assert_eq!(named(&tools, "search", path("docs")), ["docs"]);
    assert_eq!(named(&tools, "write", path("api/new.rs")), ["api/new.rs"]);
    assert_eq!(
        named(
            &tools,
            "read",
            Value::object([(
                "paths",
                Value::Array(vec![Value::string("web/src/app.ts"), Value::string("docs")]),
            )]),
        ),
        ["web/src/app.ts", "docs"]
    );
    let files = Value::Array(vec![Value::object([
        ("path", Value::string("api/lib.rs")),
        (
            "edits",
            Value::Array(vec![Value::object([
                ("old_text", Value::string("a")),
                ("new_text", Value::string("b")),
            ])]),
        ),
    ])]);
    assert_eq!(
        named(&tools, "edit", Value::object([("files", files)])),
        ["api/lib.rs"]
    );
}

#[test]
fn the_working_directory_outside_paths_and_own_storage_name_nothing() {
    let directory = Directory::new();
    let tools = Tools::new(directory.path()).unwrap();
    let outside = Directory::new();
    let outside = outside.path().to_string_lossy().into_owned();
    for arguments in [
        path("."),
        path(&outside),
        path("tmp:notes.md"),
        path("history:1"),
        path("skill:review/SKILL.md"),
    ] {
        assert!(named(&tools, "read", arguments).is_empty());
    }
    // A search over the whole directory names no folder, whatever it finds.
    assert!(
        named(
            &tools,
            "search",
            Value::object([("pattern", Value::string("x"))])
        )
        .is_empty()
    );
    assert!(
        named(
            &tools,
            "bash",
            Value::object([("command", Value::string("cd web"))])
        )
        .is_empty()
    );
}

#[test]
fn commands_name_an_explicit_working_directory_and_steps_name_their_calls() {
    let directory = Directory::new();
    let tools = Tools::new(directory.path()).unwrap();
    assert_eq!(
        named(
            &tools,
            "exec",
            Value::object([
                ("executable", Value::string("cargo")),
                ("cwd", Value::string("api")),
            ]),
        ),
        ["api"]
    );
    assert!(
        named(
            &tools,
            "exec",
            Value::object([("executable", Value::string("cargo"))])
        )
        .is_empty()
    );
    let steps = Value::Array(vec![
        Value::object([
            ("tool", Value::string("read")),
            (
                "arguments",
                Value::object([("paths", Value::string(r#"["app/one","lib/two"]"#))]),
            ),
        ]),
        Value::object([
            ("tool", Value::string("jecode.read")),
            ("arguments", path("docs/guide.md")),
        ]),
        Value::object([
            ("tool", Value::string("list")),
            ("arguments", Value::string(path("web").encode())),
        ]),
    ]);
    assert_eq!(
        named(&tools, "steps", Value::object([("steps", steps)])),
        ["app/one", "lib/two", "docs/guide.md", "web"]
    );
}

#[test]
fn references_keep_their_workspace_relative_suffix() {
    let directory = Directory::new();
    let tools = Tools::new(directory.path()).unwrap();
    assert_eq!(
        tools.addressed_path("web/src/app.ts").as_deref(),
        Some(Path::new("web/src/app.ts"))
    );
    assert_eq!(
        tools.addressed_path("api").as_deref(),
        Some(Path::new("api"))
    );
    let absolute = crate::disk::plain(&tools.root().join("web/src/app.ts"));
    assert_eq!(
        tools.addressed_path(&absolute),
        tools.addressed_path("web/src/app.ts"),
    );
    assert_eq!(
        tools.addressed_path("web/src/../app.ts").as_deref(),
        Some(Path::new("web/src/../app.ts")),
    );
}

#[cfg(windows)]
#[test]
fn addressed_unc_paths_skip_probes_unless_lexically_inside_the_workspace() {
    let root = Path::new(r"\\?\UNC\audit-a.invalid\share\workspace");
    for path in [
        r"\\audit-b.invalid\share\workspace\file",
        r"\\?\UNC\audit-a.invalid\other\workspace\file",
        r"\\audit-a.invalid\share\workspace\..\file",
        r"\\\audit-a.invalid\share\workspace\file",
    ] {
        assert_eq!(
            addressed_suffix(root, Path::new(path), |_| panic!("would resolve {path}")),
            None,
        );
    }
    let alias = Path::new(r"\\AUDIT-A.INVALID\Share\Workspace");
    let file = alias.join("missing.txt");
    assert_eq!(
        addressed_suffix(root, &file, |prefix| (prefix == alias)
            .then(|| root.to_path_buf())),
        Some(Path::new("missing.txt")),
    );
}
