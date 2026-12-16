use super::*;
use crate::sessions::{Store, layout};

#[test]
fn sessions_tmp_lists_previews_and_clears_only_the_explicit_target() {
    let home = Directory::new();
    let project = Directory::new();
    let context = configured(&home);
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let id = session(&home, project.path(), "Inspect tmp:build/log");
    let root = store.temporary_area(&id).unwrap().ensure().unwrap();
    fs::create_dir(root.join("build")).unwrap();
    fs::write(root.join("build/log"), b"result").unwrap();
    fs::write(root.join(KEY), b"more").unwrap();
    let unsaved = store.temporary_area("7").unwrap().ensure().unwrap();
    fs::write(unsaved.join("probe"), b"keep").unwrap();
    let run = |action, args: &[&str]| {
        let mut cmd = command("sessions", action, args);
        cmd.values.push(("json", None));
        sessions::run_in(&context, &cmd, project.path(), &mut Vec::new())
    };
    let list = run("tmp", &[]).unwrap();
    assert!(list.text.contains("requires a saved session"));
    assert_eq!(list.value.get("bytes"), Some(&Value::number(14)));
    assert!(run("clean-tmp", &["7"]).is_err());
    assert!(!store.session_directory("7").join(layout::LOCK).exists());
    let preview = run("tmp", &[&id]).unwrap();
    assert!(preview.text.contains("tmp:build/log"));
    assert!(preview.text.contains("Preview only"));
    assert!(!printed(&preview).contains(KEY));
    assert_eq!(preview.value.get("bytes"), Some(&Value::number(10)));
    assert!(root.join("build/log").exists());
    let result = run("clean-tmp", &[&id]).unwrap();
    assert_eq!(result.value.get("cleaned"), Some(&Value::Bool(true)));
    assert!(!root.join("build").exists());
    assert!(unsaved.join("probe").exists());
    assert_eq!(
        run("tmp", &[]).unwrap().value.get("bytes"),
        Some(&Value::number(4))
    );
    assert!(store.read(&id).is_ok());
    // An empty area needs no confirmation, even without a terminal or --yes.
    let mut empty = command("sessions", "clean-tmp", &[&id]);
    empty.values.clear();
    let report = sessions::run_in(&context, &empty, project.path(), &mut Vec::new()).unwrap();
    assert!(report.text.contains("already empty"), "{}", report.text);
    assert_eq!(report.value.get("cleaned"), Some(&Value::Bool(false)));
    assert!(
        report
            .value
            .get("impact")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("already empty")
    );
    let preview = run("tmp", &[&id]).unwrap();
    assert!(!preview.text.contains("clean-tmp"));
    assert!(!preview.text.contains("Earlier tmp:"));
}

#[test]
fn sessions_tmp_distinguishes_empty_directories_and_zero_byte_files_from_no_work() {
    let home = Directory::new();
    let project = Directory::new();
    let context = configured(&home);
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let id = session(&home, project.path(), "Build");
    let root = store.temporary_area(&id).unwrap().ensure().unwrap();
    let run = |action| {
        sessions::run_in(
            &context,
            &command("sessions", action, &[&id]),
            project.path(),
            &mut Vec::new(),
        )
        .unwrap()
    };
    fs::create_dir(root.join("build")).unwrap();
    assert!(run("tmp").text.contains("Only empty directories"));
    assert_eq!(
        run("clean-tmp").value.get("cleaned"),
        Some(&Value::Bool(true))
    );
    assert!(!root.join("build").exists());
    fs::write(root.join("empty"), b"").unwrap();
    let preview = run("tmp");
    assert!(preview.text.contains("tmp:empty"));
    assert_eq!(preview.value.get("cleaned"), Some(&Value::Bool(false)));
    assert_eq!(
        run("clean-tmp").value.get("cleaned"),
        Some(&Value::Bool(true))
    );
    assert!(!root.join("empty").exists());
}

#[test]
fn sessions_tmp_text_shows_the_first_sorted_references_as_written() {
    let home = Directory::new();
    let project = Directory::new();
    let context = configured(&home);
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let id = session(&home, project.path(), "Build");
    let root = store.temporary_area(&id).unwrap().ensure().unwrap();
    for index in 0..12 {
        fs::write(root.join(format!("f{index:02}")), b"x").unwrap();
    }
    // Quotes and combining marks are valid names, shown without escapes.
    for name in ["a'quote", "ae\u{301}"] {
        fs::write(root.join(name), b"x").unwrap();
    }
    let preview = sessions::run_in(
        &context,
        &command("sessions", "tmp", &[&id]),
        project.path(),
        &mut Vec::new(),
    )
    .unwrap();
    let shown: Vec<_> = preview
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("  tmp:"))
        .collect();
    let mut expected = vec!["a'quote", "ae\u{301}"];
    let numbered: Vec<_> = (0..8).map(|index| format!("f{index:02}")).collect();
    expected.extend(numbered.iter().map(String::as_str));
    assert_eq!(shown, expected, "{}", preview.text);
    assert!(preview.text.contains("... and 4 more"), "{}", preview.text);
    let all = preview.value.get("references").and_then(Value::as_array);
    assert_eq!(all.map(<[Value]>::len), Some(14));
}
