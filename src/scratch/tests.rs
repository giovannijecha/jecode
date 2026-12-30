use super::*;
use crate::{sessions::Store, test_support::Directory, tools::Tools};

fn area(home: &Directory, project: &Directory, id: &str) -> Area {
    Store::new(home.path().join("user data"), project.path())
        .unwrap()
        .temporary_area(id)
        .unwrap()
}

#[test]
fn simultaneous_first_uses_publish_one_complete_ownership_record() {
    let home = Directory::new();
    let project = Directory::new();
    let temporary = area(&home, &project, "123-1-0");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let temporary = &temporary;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let (_, file) = temporary
                        .file(&format!("parallel/{index}.txt"), true)
                        .unwrap();
                    fs::write(file, "complete").unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    assert_eq!(
        fs::read_dir(temporary.path().join("parallel"))
            .unwrap()
            .count(),
        8
    );
}

#[test]
fn shared_areas_coordinate_concurrent_first_uses() {
    let home = Directory::new();
    let project = Directory::new();
    let temporary = area(&home, &project, "123-1-1");
    let shared: Vec<_> = (0..8).map(|_| temporary.share()).collect();
    let barrier = std::sync::Barrier::new(shared.len());
    std::thread::scope(|scope| {
        let workers: Vec<_> = shared
            .into_iter()
            .enumerate()
            .map(|(index, copy)| {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let (_, file) = copy.file(&format!("shared/{index}.txt"), true).unwrap();
                    fs::write(file, "complete").unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    assert_eq!(
        fs::read_dir(temporary.path().join("shared"))
            .unwrap()
            .count(),
        8
    );
}

fn call(tools: &Tools, name: &str, entries: &[(&str, &str)]) -> Value {
    let arguments = Value::Object(
        entries
            .iter()
            .map(|(key, value)| ((*key).into(), Value::string(*value)))
            .collect(),
    );
    let result = tools.execute(name, &arguments.encode());
    assert!(result.get("error").is_none(), "{result:?}");
    result
}

#[test]
fn all_four_tools_share_the_session_area_without_changing_the_project_cwd() {
    let home = Directory::new();
    let project = Directory::new();
    fs::write(project.path().join("project.txt"), "project\n").unwrap();
    let temporary = area(&home, &project, "123-1-0");
    let root = temporary.ensure().unwrap();
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_output(
        home.path().join("outputs"),
        crate::redact::Redactor::empty(),
    );
    tools.configure_temporary(temporary);
    call(
        &tools,
        "write",
        &[
            ("path", "tmp:probes/check.sh"),
            ("content", "printf 'before\\n'\n"),
        ],
    );
    let edited = tools.execute(
        "edit",
        &Value::object([
            ("path", Value::string("tmp:probes/check.sh")),
            (
                "edits",
                Value::Array(vec![Value::object([
                    ("old_text", Value::string("before")),
                    ("new_text", Value::string("after")),
                ])]),
            ),
        ])
        .encode(),
    );
    assert!(edited.get("error").is_none(), "{edited:?}");
    let read = call(&tools, "read", &[("path", "tmp:probes/check.sh")]);
    assert!(
        read.get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("after")
    );
    let output = tools.execute(
        "execute",
        &crate::test_support::execute_args(&[
            "cat:project.txt",
            "cat-next",
            "tmp:probes/check.sh",
            "check-tmp",
        ])
        .encode(),
    );
    assert_eq!(
        output.get("root_exit_code"),
        Some(&Value::number(0)),
        "{output:?}"
    );
    let stdout = output
        .get("stdout")
        .and_then(|s| s.get("head"))
        .unwrap()
        .as_str()
        .unwrap();
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("project"));
    assert!(lines.next().unwrap().contains("after"));
    let generated = fs::canonicalize(lines.next().unwrap()).unwrap();
    assert!(
        generated.starts_with(&root),
        "{generated:?} outside {root:?}"
    );
    assert_eq!(fs::read_to_string(generated).unwrap(), "temp");
    assert_eq!(fs::read_dir(project.path()).unwrap().count(), 1);
    let absolute = environment_path(&root.join("probes/check.sh"))
        .to_string_lossy()
        .into_owned();
    assert!(
        call(&tools, "read", &[("path", &absolute)])
            .get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("after")
    );
    #[cfg(windows)]
    {
        let msys = format!("/{}{}", absolute[..1].to_ascii_lowercase(), &absolute[2..]);
        assert!(
            call(&tools, "read", &[("path", &msys)])
                .get("content")
                .is_some()
        );
    }
}

#[cfg(windows)]
#[test]
fn native_windows_children_use_the_same_temporary_area() {
    let home = Directory::new();
    let project = Directory::new();
    let temporary = area(&home, &project, "123-2-0");
    let root = temporary.ensure().unwrap();
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_output(
        home.path().join("outputs"),
        crate::redact::Redactor::empty(),
    );
    tools.configure_temporary(temporary);
    let output = tools.execute(
        "execute",
        &Value::object([
            ("executable", Value::string("powershell.exe")),
            (
                "args",
                Value::Array(vec![
                    Value::string("-NoProfile"),
                    Value::string("-NonInteractive"),
                    Value::string("-Command"),
                    Value::string("[System.IO.Path]::GetTempFileName()"),
                ]),
            ),
        ])
        .encode(),
    );
    assert_eq!(
        output.get("root_exit_code"),
        Some(&Value::number(0)),
        "{output:?}"
    );
    let file = fs::canonicalize(
        output
            .get("stdout")
            .and_then(|s| s.get("head"))
            .unwrap()
            .as_str()
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert!(file.starts_with(root));
    assert_eq!(fs::read_dir(project.path()).unwrap().count(), 0);
}

#[test]
fn invalid_aliases_and_foreign_ownership_preserve_existing_files() {
    let home = Directory::new();
    let project = Directory::new();
    let temporary = area(&home, &project, "123-4-0");
    let (_, path) = temporary.file("keep.txt", true).unwrap();
    fs::write(&path, "keep").unwrap();
    for alias in [
        "",
        "../outside",
        "/absolute",
        "C:/absolute",
        r"..\outside",
        MARKER,
        ".JECODE-TMP.JSON",
        "file:stream",
    ] {
        assert!(temporary.file(alias, true).is_err(), "{alias}");
    }
    let other = Directory::new();
    let wrong_project = Area::new(
        home.path(),
        temporary.path().into(),
        fs::canonicalize(other.path()).unwrap(),
        "123-4-0",
    )
    .unwrap();
    assert!(wrong_project.prepare_removal().is_err());
    let wrong_session = Area::new(
        home.path(),
        temporary.path().into(),
        fs::canonicalize(project.path()).unwrap(),
        "123-4-1",
    )
    .unwrap();
    assert!(wrong_session.prepare_removal().is_err());
    fs::write(temporary.path().join(MARKER), "damaged record").unwrap();
    assert!(temporary.prepare_removal().is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "keep");
}

#[test]
fn a_nonempty_unowned_directory_is_never_adopted_or_removed() {
    let home = Directory::new();
    let project = Directory::new();
    let temporary = area(&home, &project, "123-5-0");
    fs::create_dir_all(temporary.path()).unwrap();
    fs::write(temporary.path().join("foreign.txt"), "foreign").unwrap();
    assert!(temporary.ensure().is_err());
    assert!(temporary.prepare_removal().is_err());
    assert!(!temporary.path().join(MARKER).exists());
    assert_eq!(
        fs::read_to_string(temporary.path().join("foreign.txt")).unwrap(),
        "foreign"
    );
}

#[test]
fn links_or_junctions_block_access_but_are_unlinked_on_removal() {
    let home = Directory::new();
    let project = Directory::new();
    let outside = Directory::new();
    let temporary = area(&home, &project, "123-6-0");
    temporary.ensure().unwrap();
    fs::write(temporary.path().join("keep.txt"), "keep").unwrap();
    fs::write(outside.path().join("outside.txt"), "outside").unwrap();
    let link = temporary.path().join("linked");
    crate::test_support::link_directory(outside.path(), &link);
    assert!(temporary.file("linked/outside.txt", true).is_err());
    assert!(temporary.file("linked/outside.txt", false).is_err());
    let removal = temporary.prepare_removal().unwrap().unwrap();
    assert_eq!(
        fs::read_to_string(temporary.path().join("keep.txt")).unwrap(),
        "keep"
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("outside.txt")).unwrap(),
        "outside"
    );
    removal.remove().unwrap();
    assert!(!temporary.path().exists());
    assert_eq!(
        fs::read_to_string(outside.path().join("outside.txt")).unwrap(),
        "outside"
    );
}

#[test]
fn commands_get_temp_and_tmp_only_for_a_path_windows_accepts() {
    let exported = |root: &Path| {
        let mut command = std::process::Command::new("fixture");
        export_paths(&mut command, root, None);
        let mut names = command
            .get_envs()
            .map(|(name, value)| {
                assert_eq!(value, Some(environment_path(root).as_os_str()));
                name.to_string_lossy().into_owned()
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    // A 260-unit path needs a separator and NUL, overflowing a 261-unit buffer.
    let path = |length: usize| {
        let drive = if cfg!(windows) { "C:/" } else { "/" };
        PathBuf::from(format!("{drive}{}", "a".repeat(length - drive.len())))
    };
    let non_bmp = |length: usize| {
        let drive = if cfg!(windows) { "C:/" } else { "/" };
        PathBuf::from(format!("{drive}{}🦀", "a".repeat(length - drive.len() - 2)))
    };
    let all = ["JECODE_TMP", "TEMP", "TMP", "TMPDIR"];
    assert_eq!(exported(&path(259)), all);
    let long = path(260);
    let kept: &[&str] = if cfg!(windows) {
        &["JECODE_TMP", "TMPDIR"]
    } else {
        &all
    };
    assert_eq!(exported(&long), kept);
    assert_eq!(exported(&path(261)), kept);
    assert_eq!(exported(&non_bmp(259)), all);
    assert_eq!(exported(&non_bmp(260)), kept);
    let instructions = Area::new(
        long.ancestors().last().unwrap(),
        long.clone(),
        PathBuf::from("/project"),
        "123-7-0",
    )
    .unwrap()
    .instructions();
    assert_eq!(
        instructions.contains("\"TEMP\""),
        !cfg!(windows),
        "{instructions}"
    );
}
