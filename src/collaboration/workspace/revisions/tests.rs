use super::super::{Mode, tests::fixture};
use super::*;

const FILE: &str = "tracked.txt";

fn begin_replacement(workspace: &Workspace) -> install::PendingFile {
    let source = workspace.root().join(FILE);
    fs::write(&source, "version one\n").unwrap();
    let before = files::observe(&workspace.project, FILE).unwrap();
    let after = files::observe(workspace.root(), FILE).unwrap();
    let Fingerprint::File { mode, .. } = after else {
        panic!("Expected a regular file");
    };
    let mut staged = install::stage(
        &workspace.project.join(FILE),
        fs::File::open(source).unwrap(),
        mode,
    )
    .unwrap();
    let intent = Pending::new(FILE, staged.temporary(), &before, &after);
    let mut revisions = Revisions::load(workspace).unwrap();
    revisions.begin(workspace, intent).unwrap();
    staged.keep_for_recovery();
    staged
}

fn integrate_current_review(workspace: &Workspace) -> Value {
    let view = workspace.inspect().unwrap();
    let token = view.get("review_token").and_then(Value::as_str).unwrap();
    workspace.integrate(&[FILE.to_owned()], token).unwrap()
}

fn expect_applied(result: &Value) {
    assert_eq!(
        result.get("applied").and_then(Value::as_array).unwrap(),
        &[Value::string(FILE)]
    );
    assert!(
        result
            .get("failed")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn recovers_a_replacement_interrupted_after_the_rename() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    begin_replacement(&workspace).install().unwrap();

    let resumed = Workspace::from_value(&workspace.value()).unwrap();
    fs::write(resumed.root().join(FILE), "version two\n").unwrap();
    expect_applied(&integrate_current_review(&resumed));
    assert_eq!(
        fs::read_to_string(project.join(FILE)).unwrap(),
        "version two\n"
    );
    resumed.close().unwrap();
}

#[test]
fn an_uninstalled_stage_cannot_establish_a_reference() {
    let (_temp, project, storage) = fixture();
    let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
    let staged = begin_replacement(&workspace);
    let temporary = staged.temporary().to_path_buf();
    drop(staged);

    // The parent arrives at the proposed text independently.
    fs::write(project.join(FILE), "version one\n").unwrap();
    let resumed = Workspace::from_value(&workspace.value()).unwrap();
    fs::write(resumed.root().join(FILE), "version two\n").unwrap();
    let result = integrate_current_review(&resumed);
    assert_eq!(
        result
            .get("conflicts")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fs::read_to_string(project.join(FILE)).unwrap(),
        "version one\n"
    );
    assert!(!temporary.exists());
    resumed.close().unwrap();
}

#[test]
fn recovers_a_deletion_interrupted_after_the_rename() {
    for reference_saved in [false, true] {
        let (_temp, project, storage) = fixture();
        let workspace = Workspace::prepare(&project, &storage, "a1", Mode::Isolated).unwrap();
        let destination = project.join(FILE);
        let staging = disk::temporary_beside(&destination);
        fs::create_dir(&staging).unwrap();
        let before = files::observe(&workspace.project, FILE).unwrap();
        let intent = Pending::new(FILE, &staging, &before, &Fingerprint::Absent);
        fs::remove_file(workspace.root().join(FILE)).unwrap();
        let mut revisions = Revisions::load(&workspace).unwrap();
        revisions.begin(&workspace, intent).unwrap();
        fs::rename(&destination, staging.join("original")).unwrap();
        if reference_saved {
            revisions.applied.insert(FILE.into(), Fingerprint::Absent);
            revisions.pending.as_mut().unwrap().outcome = Some(true);
            revisions.save(&workspace).unwrap();
        }

        let resumed = Workspace::from_value(&workspace.value()).unwrap();
        fs::write(resumed.root().join(FILE), "restored\n").unwrap();
        expect_applied(&integrate_current_review(&resumed));
        assert_eq!(fs::read_to_string(&destination).unwrap(), "restored\n");
        assert!(!staging.exists());
        resumed.close().unwrap();
    }
}
