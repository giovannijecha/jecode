use super::*;
use crate::test_support::Directory;
use std::fs;
use std::path::Path;

fn tools(directory: &Directory) -> Tools {
    for folder in ["web/src", "api", "docs"] {
        fs::create_dir_all(directory.path().join(folder)).unwrap();
    }
    fs::write(directory.path().join("web/src/app.ts"), "app").unwrap();
    Tools::new(directory.path()).unwrap()
}

fn named(tools: &Tools, name: &str, arguments: Value) -> Vec<String> {
    tools
        .addressed_directories(name, &arguments.encode())
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

fn path(value: &str) -> Value {
    Value::object([("path", Value::string(value))])
}

#[test]
fn file_tools_name_the_folder_of_each_path_they_address() {
    let directory = Directory::new();
    let tools = tools(&directory);
    assert_eq!(named(&tools, "read", path("web/src/app.ts")), ["web/src"]);
    assert_eq!(named(&tools, "list", path("api")), ["api"]);
    assert_eq!(named(&tools, "search", path("docs")), ["docs"]);
    // A new file names the folder it will be created in.
    assert_eq!(named(&tools, "write", path("api/new.rs")), ["api"]);
    assert_eq!(
        named(
            &tools,
            "read",
            Value::object([(
                "paths",
                Value::Array(vec![Value::string("web/src/app.ts"), Value::string("docs")]),
            )]),
        ),
        ["web/src", "docs"]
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
        ["api"]
    );
}

#[test]
fn the_working_directory_outside_paths_and_own_storage_name_nothing() {
    let directory = Directory::new();
    let tools = tools(&directory);
    let outside = Directory::new();
    let outside = outside.path().to_string_lossy().into_owned();
    for arguments in [
        path("README.md"),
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
    let tools = tools(&directory);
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
            ("arguments", path("docs/guide.md")),
        ]),
        Value::object([
            ("tool", Value::string("list")),
            ("arguments", Value::string(path("web").encode())),
        ]),
    ]);
    assert_eq!(
        named(&tools, "steps", Value::object([("steps", steps)])),
        ["docs", "web"]
    );
}

#[test]
fn a_referenced_path_names_its_folder_relative_to_the_working_directory() {
    let directory = Directory::new();
    let tools = tools(&directory);
    assert_eq!(
        tools.named_directory("web/src/app.ts").as_deref(),
        Some(Path::new("web").join("src").as_path())
    );
    assert_eq!(
        tools.named_directory("api").as_deref(),
        Some(Path::new("api"))
    );
    assert_eq!(tools.named_directory("AGENTS.md"), None);

    let absolute = crate::permissions::plain(&tools.root().join("web/src/app.ts"));
    assert_eq!(
        tools.named_directory(&absolute),
        tools.named_directory("web/src/app.ts"),
    );
    assert_eq!(
        tools.named_directory("web/src/../app.ts").as_deref(),
        Some(Path::new("web")),
    );
}

#[cfg(unix)]
#[test]
fn an_outside_file_link_still_names_its_own_directory() {
    let directory = Directory::new();
    let tools = tools(&directory);
    let outside = Directory::new();
    let target = outside.path().join("note.md");
    std::fs::write(&target, "Outside").unwrap();
    std::os::unix::fs::symlink(target, tools.root().join("web/outside.md")).unwrap();
    assert_eq!(
        tools.named_directory("web/outside.md").as_deref(),
        Some(Path::new("web")),
    );
}
