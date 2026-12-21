use super::*;

/// A disposable application: it beats until a `stop` file appears, and never
/// longer than 30 seconds, so a failed test still leaves nothing running.
#[test]
fn launch_fixture() {
    let Some(directory) = std::env::var_os("JECODE_LAUNCH_FIXTURE") else {
        return;
    };
    if std::env::var_os("JECODE_LAUNCH_EXIT").is_some() {
        std::process::exit(9);
    }
    if std::env::var_os("JECODE_LAUNCH_CHILD").is_some() {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", FIXTURE])
            .env_remove("JECODE_LAUNCH_CHILD")
            .env("JECODE_HOLD_FILE", "1");
        #[expect(
            clippy::zombie_processes,
            reason = "the fixture must exit before its supervised child"
        )]
        let _child = child.spawn().unwrap();
        return;
    }
    let _lock = std::env::var_os("JECODE_HOLD_FILE").map(|_| {
        let mut options = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(3);
        }
        options
            .write(true)
            .create_new(true)
            .open(Path::new(&std::env::var_os("JECODE_TMP").unwrap()).join("runners-start.txt"))
            .unwrap()
    });
    let directory = std::path::PathBuf::from(directory);
    // The guardian must not be one of the application's own children.
    #[cfg(target_os = "linux")]
    if std::env::var_os("JECODE_LAUNCH_CHILDREN").is_some() {
        let pid = std::process::id();
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
            .unwrap_or_else(|error| format!("unreadable: {error}"));
        std::fs::write(directory.join("children"), children).unwrap();
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) && !directory.join("stop").exists() {
        use std::io::Write;
        let mut beat = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join("heartbeat"))
            .unwrap();
        beat.write_all(b"x").unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A program that reaps every child before it exits would otherwise wait on a
/// guardian that itself waits for the program's group to end.
#[cfg(target_os = "linux")]
#[test]
fn the_guardian_is_not_a_child_of_the_application() {
    let workspace = Directory::new();
    let fixture = Directory::new();
    let tools = session_tools(&workspace);
    let mut args = arguments(fixture.path(), &[]);
    if let Value::Object(fields) = &mut args
        && let Some(Value::Object(env)) = fields.get_mut("env")
    {
        env.insert("JECODE_LAUNCH_CHILDREN".into(), Value::string("1"));
    }
    let result = exec(&tools, Some(Level::Full), &args, &Cancellation::default());
    wait_for_beats(fixture.path());
    let children = std::fs::read_to_string(fixture.path().join("children")).unwrap();
    finish(fixture.path());
    assert!(
        children.trim().is_empty(),
        "children {children:?}: {result:?}"
    );
}
