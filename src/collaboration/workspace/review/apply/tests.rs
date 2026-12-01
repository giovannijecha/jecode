use super::super::super::{Mode, tests::fixture};
use super::*;

const FILE: &str = "tracked.txt";

#[test]
fn source_changed_before_staging_leaves_no_saved_intent() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    let source = workspace.root().join(FILE);
    fs::write(&source, "reviewed\n").unwrap();
    let entry = Entry {
        path: FILE.into(),
        baseline: workspace.baseline.get(FILE).cloned().unwrap(),
        last_applied: None,
        child: files::observe(workspace.root(), FILE).unwrap(),
        current: files::observe(&project, FILE).unwrap(),
    };
    // The copy changes after review, so staging copies different bytes.
    fs::write(&source, "changed after review\n").unwrap();
    let mut revisions = Revisions::load(&workspace).unwrap();
    let error = install(&workspace, &entry, &mut revisions).unwrap_err();
    assert!(error.contains("Staged file changed"), "{error}");

    assert_eq!(fs::read_to_string(project.join(FILE)).unwrap(), "head\n");
    for item in fs::read_dir(&project).unwrap() {
        let name = item.unwrap().file_name();
        assert!(!crate::disk::temporary_name(&name.to_string_lossy()));
    }
    workspace.inspect().unwrap();
    workspace.close().unwrap();
}
