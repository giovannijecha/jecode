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
}
