use super::*;
use crate::{
    json::Value, redact::Redactor, sessions::Store, test_support::Directory, tools::Tools,
};

const SESSION: &str = "123-45-6";
const ID: &str = "persistent-123-45-7";

// Model only the old guardian's lock. Never start a detached application.
#[cfg(unix)]
fn guardian(path: &Path) -> File {
    let file = File::open(path).unwrap();
    file.lock().unwrap();
    file
}

#[cfg(windows)]
struct Lock(std::process::Child);

#[cfg(windows)]
impl Drop for Lock {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

#[cfg(windows)]
fn guardian(path: &Path) -> Lock {
    // Windows enforces the locked range even for reads. The old guardian
    // locked one byte beyond the record, not the data used to request stop.
    use std::{io::BufRead, process::Stdio};
    let mut child = Lock(
        crate::native::powershell()
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"
            $ErrorActionPreference='Stop'
            $file=[IO.File]::Open($env:JECODE_TEST_RECORD, 'Open', 'ReadWrite', 'ReadWrite')
            try {
                $file.Lock(4096,1)
                [Console]::WriteLine('ready')
                [void][Console]::ReadLine()
            } finally { $file.Dispose() }
        "#,
            ])
            .env("JECODE_TEST_RECORD", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    std::io::BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    child
}

#[test]
fn only_local_controls_in_the_original_session_can_stop_a_legacy_application() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let area = store.temporary_area(SESSION).unwrap();
    let dir = area.path().parent().unwrap();
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(ID);
    let original = format!("jecode.launch.v1 {SESSION} {ID}\napp.exe");
    fs::write(&path, &original).unwrap();
    assert!(running(dir, &Redactor::empty()).is_empty());
    let lock = guardian(&path);
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_temporary(store.temporary_area("123-45-8").unwrap());
    let local = tools.observe_processes(Redactor::empty());
    assert!(local.request_stop(ID).is_err());
    // The record is invalid at bind time. A later local inspection
    // must find the same guardian without another session change.
    let other = original.replace(SESSION, "999-99-9");
    let Some(mut pending) = live(&path).unwrap() else {
        panic!("expected live guardian")
    };
    let overwrite = |text: &str| {
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap()
    };
    overwrite(&other);
    tools.configure_temporary(area);
    let local = tools.observe_processes(Redactor::empty());
    assert!(local.processes().unwrap().is_empty());
    assert!(pending.stop().is_err());
    assert!(local.request_stop(ID).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), other);
    overwrite(&original);
    let apps = local.processes().unwrap();
    assert_eq!(apps.len(), 1);
    assert!(apps[0].legacy());
    assert_eq!(apps[0].command, "Legacy · app.exe");
    let changed = original.replace("app.exe", "new.exe");
    overwrite(&changed);
    assert!(
        local
            .request_stop_matching(ID, Some(&apps[0].command))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    overwrite(&original);
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    assert_eq!(listed.get("processes"), Some(&Value::Array(vec![])));
    for action in ["poll", "stop"] {
        let request = Value::object([
            ("action", Value::string(action)),
            ("process_id", Value::string(ID)),
        ]);
        assert!(
            tools
                .execute("process", &request.encode())
                .get("error")
                .is_some()
        );
    }
    tools.stop_processes();
    assert!(local.processes().is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    tools.configure_temporary(store.temporary_area(SESSION).unwrap());
    let local = tools.observe_processes(Redactor::empty());
    for _ in 0..2 {
        assert_eq!(local.request_stop(ID).unwrap().status, "stopping");
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{original}{STOP}")
    );
    drop(lock);
    assert!(local.processes().unwrap().is_empty());
    assert!(local.request_stop(ID).is_err());
}

#[test]
fn a_foreign_guardian_is_never_signalled_or_owned_by_deletion() {
    let home = Directory::new();
    let dir = home
        .path()
        .join("sessions")
        .join("0".repeat(32))
        .join(SESSION);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(ID);
    let other = format!("jecode.launch.v1 999-9-9 {ID}\nother.exe");
    fs::write(&path, &other).unwrap();
    let lock = guardian(&path);
    assert!(live(&path).is_err());
    assert!(running(&dir, &Redactor::empty()).is_empty());
    assert!(for_deletion(&path).is_err());
    drop(lock);
    assert!(matches!(for_deletion(&path), Ok(Record::Foreign)));
    assert_eq!(fs::read_to_string(&path).unwrap(), other);
}

#[test]
fn a_guardian_found_only_after_shutdown_blocks_removal_before_any_files_are_deleted() {
    let home = Directory::new();
    let project = Directory::new();
    let store = Store::new(home.path().to_owned(), project.path()).unwrap();
    let document = crate::sessions::Document::new(
        project.path().to_owned(),
        "fixture/model".into(),
        crate::effort::Effort::Default,
    )
    .unwrap();
    let area = store.temporary_area(&document.id).unwrap();
    let log = area.ensure().unwrap().join("output");
    fs::write(&log, "preserve").unwrap();
    let path = store.session_directory(&document.id).join(ID);
    let record = format!("jecode.launch.v1 {} {ID}\napp.exe", document.id);
    fs::write(&path, &record).unwrap();
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_temporary(area);
    let previous = tools.observe_processes(Redactor::empty());
    let handle = crate::sessions::Handle::new(store, document, Redactor::empty());
    let mut lock = None;
    let error = handle
        .delete(&Default::default(), || {
            tools.stop_processes();
            lock = Some(guardian(&path));
        })
        .unwrap_err();
    assert!(error.contains("still running"), "{error}");
    assert_eq!(fs::read_to_string(&log).unwrap(), "preserve");
    assert_eq!(fs::read_to_string(&path).unwrap(), record);
    // The failed deletion kept this session, but invalidated its old observer.
    assert!(previous.processes().is_none());
    let current = tools.observe_processes(Redactor::empty());
    let apps = current.processes().unwrap();
    assert_eq!(apps.len(), 1, "lost local control after failed deletion");
    assert_eq!(apps[0].id, ID);
    assert_eq!(current.request_stop(ID).unwrap().status, "stopping");
    drop(lock);
    handle.delete(&Default::default(), || {}).unwrap();
    assert!(!log.exists() && !path.exists());
}

#[test]
fn deletion_waits_for_the_guardian_to_acknowledge_stop() {
    let home = Directory::new();
    let dir = home
        .path()
        .join("sessions")
        .join("0".repeat(32))
        .join(SESSION);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(ID);
    fs::write(&path, format!("jecode.launch.v1 {SESSION} {ID}\napp.exe")).unwrap();
    let lock = guardian(&path);
    let Record::Live(app) = for_deletion(&path).unwrap() else {
        panic!("expected a live guardian")
    };
    std::thread::scope(|scope| {
        let stop = scope.spawn(move || stop_all(&mut [app]));
        let start = Instant::now();
        while !fs::read_to_string(&path).unwrap().ends_with(STOP) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!stop.is_finished());
        drop(lock);
        stop.join().unwrap().unwrap();
    });
    assert!(matches!(for_deletion(&path), Ok(Record::Ended)));
}
