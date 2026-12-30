use super::*;
use crate::test_support::Directory;

fn sleep_after_before(directory: &Directory) -> Command {
    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "[Console]::Out.Write('before'); Start-Sleep -Seconds 20",
        ])
        .current_dir(directory.path());
    command
}

fn captured(command: &mut Command) -> Started {
    start(
        command,
        None,
        &Cancellation::default(),
        CaptureOptions {
            limit: 4096,
            spools: [None, None],
        },
    )
    .unwrap()
}

#[test]
fn killed_supervisor_still_reports_the_timeout_and_its_output() {
    let directory = Directory::new();
    let mut started = captured(&mut sleep_after_before(&directory));
    // Without its stop channel the boundary falls back to killing the
    // supervisor, which can no longer send a completion report.
    started.control = None;
    let launched = Instant::now();
    let output = started
        .supervise(Some(Duration::from_millis(1500)), &Cancellation::default())
        .unwrap_or_else(|error| panic!("{}", error.message));
    assert!(output.timed_out && !output.cancelled);
    assert_eq!(output.exit_code, None);
    assert_eq!(output.stdout, b"before");
    assert!(launched.elapsed() < Duration::from_secs(10));
}

#[test]
fn killed_supervisor_still_reports_cancellation() {
    let directory = Directory::new();
    let mut started = captured(&mut sleep_after_before(&directory));
    started.control = None;
    let cancellation = Cancellation::default();
    let signal = cancellation.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        signal.cancel();
    });
    let output = started
        .supervise(None, &cancellation)
        .unwrap_or_else(|error| panic!("{}", error.message));
    timer.join().unwrap();
    assert!(output.cancelled && !output.timed_out);
    assert_eq!(output.stdout, b"before");
}

#[test]
fn verbatim_directories_become_ordinary_paths() {
    use std::path::Path;
    assert_eq!(
        windows::ordinary_path(Path::new(r"\\?\C:\Work")),
        Path::new(r"C:\Work")
    );
    assert_eq!(
        windows::ordinary_path(Path::new(r"\\?\UNC\server\share\dir")),
        Path::new(r"\\server\share\dir")
    );
    assert_eq!(
        windows::ordinary_path(Path::new(r"C:\Work")),
        Path::new(r"C:\Work")
    );
}
