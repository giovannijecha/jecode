use super::*;
use crate::test_support::Directory;
use std::fs;

const NAMED: &[&str] = &["real", "linked-inside", "linked-outside"];

fn assert_directory_links_do_not_name_their_targets(root: &Path) {
    let tools = crate::tools::Tools::new(root).unwrap();
    for link in ["linked-inside", "linked-outside"] {
        for path in [link.to_owned(), format!("{link}/note.md")] {
            let address = tools.addressed_path(&path).unwrap();
            assert!(sources::chain(root, &address).is_empty(), "{path}");
        }
        let arguments = Value::object([("cwd", Value::string(link))]).encode();
        let paths = tools.addressed_paths("execute", &arguments);
        assert_eq!(paths.len(), 1);
        assert!(sources::chain(root, &paths[0]).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn an_outside_file_link_still_names_its_own_directory() {
    let directory = Directory::new();
    let outside = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("web")).unwrap();
    fs::write(root.join("web").join(FILE_NAME), "Web rules").unwrap();
    let target = outside.path().join("note.md");
    fs::write(&target, "Outside").unwrap();
    std::os::unix::fs::symlink(target, root.join("web/outside.md")).unwrap();
    let loaded = load(&root, &["web/outside.md"]).unwrap();
    assert!(loaded.contains("Web rules"));
}

#[cfg(unix)]
#[test]
fn launch_symlinks_must_resolve_inside_the_working_directory() {
    use std::os::unix::fs::symlink;

    let directory = Directory::new();
    let outside = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let target = root.join("RULES.md");
    fs::write(&target, "Linked project rules").unwrap();
    let path = root.join(FILE_NAME);
    symlink(&target, &path).unwrap();
    assert!(load(&root, NAMED).unwrap().contains("Linked project rules"));
    fs::remove_file(&path).unwrap();
    let target = outside.path().join("RULES.md");
    fs::write(&target, "Outside project rules").unwrap();
    symlink(fs::canonicalize(target).unwrap(), &path).unwrap();
    assert!(
        load(&root, NAMED)
            .unwrap_err()
            .contains("must resolve inside")
    );
    fs::remove_file(&path).unwrap();
    symlink(root.join("MISSING.md"), path).unwrap();
    assert!(
        load(&root, NAMED)
            .unwrap_err()
            .contains("Could not resolve")
    );
}

#[cfg(unix)]
#[test]
fn directory_symlinks_are_not_traversed_even_when_they_point_inside_root() {
    use std::os::unix::fs::symlink;

    let directory = Directory::new();
    let outside = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/AGENTS.md"), "Real directory rules").unwrap();
    fs::write(outside.path().join(FILE_NAME), "Outside rules").unwrap();
    symlink(root.join("real"), root.join("linked-inside")).unwrap();
    symlink(outside.path(), root.join("linked-outside")).unwrap();
    assert_directory_links_do_not_name_their_targets(&root);
    let loaded = load(&root, NAMED).unwrap();
    assert_eq!(loaded.matches("Real directory rules").count(), 1);
    assert!(!loaded.contains("Outside rules"));
    assert!(!loaded.contains("linked-inside"));
}

#[cfg(windows)]
#[test]
fn junctions_are_not_traversed_even_when_they_point_inside_root() {
    let directory = Directory::new();
    let outside = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/AGENTS.md"), "Real directory rules").unwrap();
    fs::write(outside.path().join(FILE_NAME), "Outside rules").unwrap();
    for (name, target) in [
        ("linked-inside", root.join("real")),
        ("linked-outside", outside.path().to_path_buf()),
    ] {
        let link = root.join(name);
        let created = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(created.status.success(), "{created:?}");
    }
    assert_directory_links_do_not_name_their_targets(&root);
    let loaded = load(&root, NAMED).unwrap();
    assert_eq!(loaded.matches("Real directory rules").count(), 1);
    assert!(!loaded.contains("Outside rules"));
    assert!(!loaded.contains("linked-inside"));
}

#[cfg(windows)]
#[test]
fn file_symlinks_resolve_only_inside_the_working_directory_when_available() {
    use std::os::windows::fs::symlink_file;

    let directory = Directory::new();
    let outside = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("rules.txt"), "Linked file inside root").unwrap();
    let path = root.join(FILE_NAME);
    if symlink_file(root.join("rules.txt"), &path).is_err() {
        return; // Creating symlinks requires Windows Developer Mode or a privilege.
    }
    assert!(
        load(&root, NAMED)
            .unwrap()
            .contains("Linked file inside root")
    );
    fs::remove_file(&path).unwrap();
    fs::write(outside.path().join(FILE_NAME), "Outside rules").unwrap();
    symlink_file(outside.path().join(FILE_NAME), &path).unwrap();
    assert!(
        load(&root, NAMED)
            .unwrap_err()
            .contains("must resolve inside")
    );
}

#[cfg(unix)]
#[test]
fn enclosing_symlinks_must_resolve_inside_their_own_directory() {
    use std::os::unix::fs::symlink;

    let directory = Directory::new();
    let outer = fs::canonicalize(directory.path()).unwrap();
    let root = outer.join("project");
    fs::create_dir_all(outer.join("shared")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(outer.join("shared/RULES.md"), "Shared enclosing rules").unwrap();
    symlink(outer.join("shared/RULES.md"), outer.join(FILE_NAME)).unwrap();
    assert!(load(&root, &[]).unwrap().contains("Shared enclosing rules"));
    fs::remove_file(outer.join(FILE_NAME)).unwrap();
    fs::write(root.join("RULES.md"), "Project file").unwrap();
    symlink(root.join("RULES.md"), outer.join(FILE_NAME)).unwrap();
    assert!(load(&root, &[]).unwrap().contains("Project file"));
    let elsewhere = Directory::new();
    fs::write(elsewhere.path().join("RULES.md"), "Elsewhere").unwrap();
    fs::remove_file(outer.join(FILE_NAME)).unwrap();
    symlink(elsewhere.path().join("RULES.md"), outer.join(FILE_NAME)).unwrap();
    assert!(
        load(&root, &[])
            .unwrap_err()
            .contains("must resolve inside")
    );
}
