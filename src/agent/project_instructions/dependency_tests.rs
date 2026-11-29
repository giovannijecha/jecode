use super::*;
use crate::test_support::Directory;
use std::fs;

const DEPENDENCIES: [&str; 6] = [
    "node_modules/package",
    ".venv/lib/package",
    "vendor/package",
    "src/node_modules/package",
    "src/.venv/lib/package",
    "src/vendor/package",
];

fn assert_dependency_rules_are_excluded(rules: &[u8]) {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    for (path, text) in [
        ("AGENTS.md", "Project rules"),
        ("src/AGENTS.md", "Source rules"),
        (".local/AGENTS.md", "Local rules"),
        ("target/AGENTS.md", "Build rules"),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    fs::write(root.join(".gitignore"), ".local/\ntarget/\n").unwrap();
    for path in DEPENDENCIES {
        let folder = root.join(path);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("AGENTS.md"), rules).unwrap();
    }
    // Even a conversation working inside a package does not load its rules.
    let mut named = vec!["src", ".local", "target"];
    named.extend(DEPENDENCIES);
    let content = load(&root, &named).unwrap();
    for text in [
        "Project rules",
        "Source rules",
        "Local rules",
        "Build rules",
    ] {
        assert!(content.contains(text), "Missing {text}");
    }
    for path in DEPENDENCIES {
        assert!(
            !content.contains(path),
            "Loaded dependency rules from {path}"
        );
    }
}

#[test]
fn dependency_instructions_do_not_enter_the_model_context() {
    assert_dependency_rules_are_excluded(b"Third-party package rules");
}

#[test]
fn invalid_dependency_instructions_do_not_block_turns() {
    assert_dependency_rules_are_excluded(&[0xff, 0xfe]);
}

#[test]
fn large_dependency_instructions_stay_out_of_context() {
    assert_dependency_rules_are_excluded(&vec![b'x'; 72 * 1024]);
}

#[test]
fn a_dependency_or_temporary_directory_can_be_the_launch_root_without_host_rules() {
    let mut folders = vec!["vendor", ".tmp", "node_modules"];
    if cfg!(windows) {
        folders.push("VENDOR");
    }
    for name in folders {
        let directory = Directory::new();
        fs::write(directory.path().join(FILE_NAME), "Host project rules").unwrap();
        let root = directory.path().join(name);
        fs::create_dir(&root).unwrap();
        fs::write(root.join(FILE_NAME), "Selected project rules").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let loaded = load(&root, &[]).unwrap();
        assert!(loaded.contains("Selected project rules"), "{name}");
        assert!(!loaded.contains("Host project rules"), "{name}");
    }
}

#[test]
fn a_launch_inside_a_package_inherits_nothing_beyond_the_package_folder() {
    let directory = Directory::new();
    fs::write(directory.path().join(FILE_NAME), "Host project rules").unwrap();
    let package = directory.path().join("node_modules/package");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        directory.path().join("node_modules").join(FILE_NAME),
        "Folder rules",
    )
    .unwrap();
    fs::write(package.join(FILE_NAME), "Package rules").unwrap();
    let root = fs::canonicalize(package.join("src")).unwrap();
    let loaded = load(&root, &[]).unwrap();
    assert!(loaded.contains("Package rules"));
    assert!(!loaded.contains("Folder rules"));
    assert!(!loaded.contains("Host project rules"));
}

#[test]
fn temporary_working_directories_do_not_load_nested_instructions() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("AGENTS.md"), "Project rules").unwrap();
    let clone = "target/cli-isolated/.codex/.tmp/plugins-clone/skill";
    fs::create_dir_all(root.join(clone)).unwrap();
    fs::write(root.join("target/AGENTS.md"), "Build rules").unwrap();
    fs::write(
        root.join(clone).join("AGENTS.md"),
        "Temporary checkout rules",
    )
    .unwrap();
    let loaded = load(&root, &[clone]).unwrap();
    assert!(loaded.contains("Project rules"));
    assert!(loaded.contains("Build rules"));
    assert!(!loaded.contains("plugins-clone"));
}

#[test]
fn root_temporary_working_directory_does_not_load_instructions() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("AGENTS.md"), "Project rules").unwrap();
    fs::create_dir(root.join(".tmp")).unwrap();
    fs::write(root.join(".tmp/AGENTS.md"), [0xff, 0xfe]).unwrap();
    let loaded = load(&root, &[".tmp"]).unwrap();
    assert!(loaded.contains("Project rules"));
    assert!(!loaded.contains(".tmp"));
}
