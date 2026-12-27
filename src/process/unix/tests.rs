use crate::{cancel::Cancellation, process, test_support::Directory};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const OWNER: &str = "process::unix::tests::owner_exit_fixture";

#[test]
fn owner_exit_fixture() {
    let Some(mode) = std::env::var_os("JECODE_UNIX_OWNER_FIXTURE") else {
        return;
    };
    let directory =
        std::path::PathBuf::from(std::env::var_os("JECODE_UNIX_OWNER_DIRECTORY").unwrap());
    let mut command = Command::new(crate::shell::executable().unwrap());
    command
        .args(["--noprofile", "--norc", "-c", "printf '%s' \"$$\" > group; sleep 20 & printf '%s' \"$!\" > descendant; printf 'started\\n'; wait"])
        .current_dir(&directory);
    process::run_observed(
        &mut command,
        (mode == "input-exit").then(|| vec![b'x'; 1024 * 1024]),
        None,
        4096,
        &Cancellation::default(),
        None,
        &mut |_| {
            std::fs::write(directory.join("owner-ready"), b"ready").unwrap();
            // The parent observes live descendants before releasing or killing
            // their owner. No survival timer starts while the owner is alive.
            let started = Instant::now();
            while !directory.join("release-owner").exists() {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "owner was not released"
                );
                thread::sleep(Duration::from_millis(10));
            }
            if mode == "exit" || mode == "input-exit" {
                std::process::exit(0);
            }
            Ok(())
        },
    )
    .unwrap();
}

struct OwnerFixture<'a> {
    child: Child,
    directory: &'a Directory,
}

impl Drop for OwnerFixture<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Also clean the regression's group if the assertion fails on old code.
        if let Ok(group) = std::fs::read_to_string(self.directory.path().join("group")) {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", group.trim())])
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn live_group(group: u32) -> Vec<u32> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "pgid=", "-o", "stat="])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Could not inspect the process group"
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid: u32 = fields.next().unwrap().parse().unwrap();
            let pgid: u32 = fields.next().unwrap().parse().unwrap();
            let state = fields.next().unwrap();
            // A killed orphan may await reaping by init; it can no longer run.
            (pgid == group && !state.starts_with('Z')).then_some(pid)
        })
        .collect()
}

fn owner_disappears(mode: &str, delay: Duration) {
    let directory = Directory::new();
    let mut owner = OwnerFixture {
        child: Command::new(std::env::current_exe().unwrap())
            .args(["--exact", OWNER, "--nocapture"])
            .env("JECODE_UNIX_OWNER_FIXTURE", mode)
            .env("JECODE_UNIX_OWNER_DIRECTORY", directory.path())
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        directory: &directory,
    };
    let started = Instant::now();
    while !directory.path().join("owner-ready").exists() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "owner did not observe the target starting"
        );
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(delay);
    let pid = |name| {
        std::fs::read_to_string(directory.path().join(name))
            .unwrap()
            .parse::<u32>()
            .unwrap()
    };
    let group = pid("group");
    let descendant = pid("descendant");
    let live = live_group(group);
    assert!(live.contains(&group), "target exited before its owner");
    assert!(
        live.contains(&descendant),
        "descendant exited before its owner"
    );
    assert!(owner.child.try_wait().unwrap().is_none());
    if mode == "kill" {
        owner.child.kill().unwrap();
    } else {
        std::fs::write(directory.path().join("release-owner"), b"exit").unwrap();
    }
    let started = Instant::now();
    let status = loop {
        if let Some(status) = owner.child.try_wait().unwrap() {
            break status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "owner did not exit"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.success(), mode != "kill", "unexpected owner exit");
    let stopped = Instant::now();
    loop {
        let live = live_group(group);
        if live.is_empty() {
            break;
        }
        assert!(
            stopped.elapsed() < Duration::from_secs(5),
            "process group survived its owner: {live:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn owner_exit_without_dropping_state_stops_commands() {
    owner_disappears("exit", Duration::ZERO);
}

#[test]
fn owner_sigkill_stops_commands() {
    owner_disappears("kill", Duration::ZERO);
}

#[test]
fn delayed_owner_exit_still_stops_commands() {
    owner_disappears("exit", Duration::from_secs(2));
}

#[test]
fn owner_exit_stops_a_blocked_input_relay() {
    owner_disappears("input-exit", Duration::from_millis(100));
}

#[test]
fn binary_input_arguments_environment_and_exit_status_survive_the_boundary() {
    let directory = Directory::new();
    let mut command = Command::new(crate::shell::executable().unwrap());
    command
        .args([
            "--noprofile",
            "--norc",
            "-c",
            "cat; printf '%s\\n' \"$1\" \"$FIXTURE_VALUE\"; printf err >&2; exit 17",
            "fixture",
            "\"quoted\" $literal\nline",
        ])
        .env("FIXTURE_VALUE", "hello λ")
        .current_dir(directory.path());
    let mut expected = vec![0, 255, 10, 13];
    expected.extend(std::iter::repeat_n(b'x', 256 * 1024));
    let input = expected.clone();
    expected.extend_from_slice("\"quoted\" $literal\nline\nhello λ\n".as_bytes());
    let output = process::run_observed(
        &mut command,
        Some(input),
        Duration::from_secs(5),
        expected.len(),
        &Cancellation::default(),
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(output.stdout, expected);
    assert_eq!(output.stderr, b"err");
    assert_eq!(output.exit_code, Some(17));
    assert!(!output.timed_out && !output.cancelled);
}

#[test]
fn blocked_input_does_not_delay_cancellation() {
    let directory = Directory::new();
    let mut command = Command::new(crate::shell::executable().unwrap());
    command
        .args(["--noprofile", "--norc", "-c", "printf ready; sleep 20"])
        .current_dir(directory.path());
    let cancellation = Cancellation::default();
    let signal = cancellation.clone();
    let started = Instant::now();
    let output = process::run_observed(
        &mut command,
        Some(vec![0; 1024 * 1024]),
        None,
        4096,
        &cancellation,
        None,
        &mut |_| {
            signal.cancel();
            Ok(())
        },
    )
    .unwrap();
    assert!(output.cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn input_eof_arrives_while_the_owner_remains_alive() {
    let mut command = Command::new("cat");
    let output = process::run_observed(
        &mut command,
        Some(Vec::new()),
        Duration::from_secs(2),
        4096,
        &Cancellation::default(),
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert!(!output.timed_out);
    assert!(output.stdout.is_empty());
}

fn assert_no_supervision_children(input: Option<&str>) {
    // `cat` reads the child list of its own thread before consuming stdin.
    let mut command = Command::new("cat");
    command.args(["/proc/thread-self/children", "-"]);
    let output = process::run_observed(
        &mut command,
        input.map(|text| text.as_bytes().to_vec()),
        Duration::from_secs(2),
        input.map_or(4096, |text| text.len() + 4096),
        &Cancellation::default(),
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert!(!output.timed_out);
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.input_error, None);
    assert_eq!(
        std::str::from_utf8(&output.stdout).unwrap(),
        input.unwrap_or_default(),
        "the target must not inherit children from the supervisor"
    );
}

#[test]
fn target_sees_no_supervision_children() {
    assert_no_supervision_children(None);
}

#[test]
fn target_with_stdin_sees_no_supervision_children() {
    // More than the pipe can buffer, so the input relay must still exist
    // when the target reads its own child list before consuming stdin.
    let input = "stdin canary\n".repeat(32_768);
    assert_no_supervision_children(Some(&input));
}

#[test]
fn reopening_stdin_reads_input_and_reaches_eof() {
    for input in [Vec::new(), b"canary\n".to_vec()] {
        let mut command = Command::new("cat");
        command.arg("/dev/stdin");
        let output = process::run_observed(
            &mut command,
            Some(input.clone()),
            Duration::from_secs(2),
            4096,
            &Cancellation::default(),
            None,
            &mut |_| Ok(()),
        )
        .unwrap();
        assert_eq!(output.exit_code, Some(0), "timed out: {}", output.timed_out);
        assert!(!output.timed_out);
        assert_eq!(output.stdout, input);
        assert_eq!(output.input_error, None);
    }
}

#[test]
fn missing_executable_is_reported_before_execution() {
    let directory = Directory::new();
    let error = super::spawn(
        &Command::new(directory.path().join("absent")),
        Some(vec![0; 8192]),
        &Cancellation::default(),
    )
    .err()
    .unwrap();
    assert!(!error.started);
    assert!(error.message.contains("Could not start process"));
}

#[test]
fn inherited_shell_tracing_cannot_print_target_arguments() {
    let mut command = Command::new("printf");
    command
        .args(["%s", "fixture-private-value"])
        .env("SHELLOPTS", "xtrace");
    let output = process::run_observed(
        &mut command,
        None,
        Duration::from_secs(2),
        4096,
        &Cancellation::default(),
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(output.stdout, b"fixture-private-value");
    assert!(output.stderr.is_empty(), "Shell tracing reached stderr");
}

const LATE_CAPTURE_EOF: &str = "process::unix::tests::late_capture_eof_fixture";

fn read_gate_byte(stream: &mut std::os::unix::net::UnixStream) -> std::io::Result<u8> {
    use std::io::{Error, ErrorKind, Read};
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut byte = [0];
    loop {
        match stream.read(&mut byte) {
            Ok(1) => return Ok(byte[0]),
            Ok(0) => return Err(Error::from(ErrorKind::UnexpectedEof)),
            Ok(_) => unreachable!(),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                return Err(Error::from(ErrorKind::TimedOut));
            }
            Err(error) => return Err(error),
        }
    }
}

#[test]
fn late_capture_eof_fixture() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    let Some(mode) = std::env::var_os("JECODE_LATE_CAPTURE_EOF_MODE") else {
        return;
    };
    let gate = std::env::var_os("JECODE_LATE_CAPTURE_EOF_GATE").unwrap();
    if mode == "holder" || mode == "root-outside" {
        let mut stream = UnixStream::connect(gate).unwrap();
        stream.write_all(b"r").unwrap();
        read_gate_byte(&mut stream).unwrap();
        std::io::stdout()
            .write_all(b"LATE_CAPTURE_OUTPUT\n")
            .unwrap();
        return;
    }
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", LATE_CAPTURE_EOF])
        .env("JECODE_LATE_CAPTURE_EOF_MODE", "holder")
        .env("JECODE_LATE_CAPTURE_EOF_GATE", gate)
        .process_group(0)
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::io::stdout().write_all(b"ROOT_READY\n").unwrap();
    holder.wait().unwrap();
}

#[test]
fn capture_probe_records_eof_after_unknown_cleanup() {
    stop_with_capture_holder(false);
}

#[test]
fn cancellation_stops_a_descendant_in_another_process_group() {
    stop_with_capture_holder(true);
}

fn stop_with_capture_holder(expect_stopped: bool) {
    use crate::{output, redact::Redactor};
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc;

    struct Gate {
        path: std::path::PathBuf,
        release: Option<UnixStream>,
    }
    impl Drop for Gate {
        fn drop(&mut self) {
            if let Some(mut stream) = self.release.take() {
                let _ = stream.write_all(b"x");
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }
    let directory = Directory::new();
    let mut gate = Gate {
        path: std::path::PathBuf::from(format!("/tmp/jceof-{}", crate::sessions::identifier())),
        release: None,
    };
    let listener = UnixListener::bind(&gate.path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let cancellation = Cancellation::default();
    let (sender, receiver) = mpsc::channel();
    let acceptor = thread::spawn(move || {
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => return Err(error),
                }
            };
            read_gate_byte(&mut stream)?;
            Ok::<_, std::io::Error>(stream)
        })();
        let _ = sender.send(result);
    });
    let store = output::Store::new(directory.path().join("output"), Redactor::empty());
    let logs = store.create().unwrap();
    let stdout = store.resolve(&logs.stdout_ref).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", LATE_CAPTURE_EOF])
        .env(
            "JECODE_LATE_CAPTURE_EOF_MODE",
            if expect_stopped {
                "root-inside"
            } else {
                "root-outside"
            },
        )
        .env("JECODE_LATE_CAPTURE_EOF_GATE", &gate.path);
    let started =
        process::start_logged(&mut command, &cancellation, [logs.stdout, logs.stderr]).unwrap();
    let probe = started.capture_probe();
    // Cancel only once start has returned: its startup handshake also honors
    // cancellation, and the holder may connect before that handshake ends.
    let holder = receiver.recv_timeout(Duration::from_secs(6));
    gate.release = Some(holder.unwrap().unwrap());
    let outside_writer = (!expect_stopped).then(|| {
        // Keep a writer in the test process, outside the supervised session.
        std::fs::OpenOptions::new()
            .write(true)
            .open(format!("/proc/{}/fd/1", started.child.id()))
            .unwrap()
    });
    cancellation.cancel();
    let result = started.supervise(None, &cancellation, &mut |_| Ok(()));
    if expect_stopped {
        acceptor.join().unwrap();
        assert!(result.unwrap().cancelled);
        assert!(probe.eof_at()[0].is_some());
        return;
    }
    let error = result.err().unwrap().message;
    assert!(error.contains("output capture remains active"), "{error}");
    assert_eq!(probe.eof_at()[0], None, "stdout EOF was already observed");
    let unknown_at = Instant::now();
    outside_writer
        .unwrap()
        .write_all(b"LATE_CAPTURE_OUTPUT\n")
        .unwrap();
    acceptor.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let eof_at = loop {
        if let Some(eof_at) = probe.eof_at()[0] {
            break eof_at;
        }
        assert!(Instant::now() < deadline, "late stdout EOF missing");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(eof_at > unknown_at, "EOF did not follow unknown cleanup");
    assert!(
        std::fs::read_to_string(stdout)
            .unwrap()
            .contains("LATE_CAPTURE_OUTPUT"),
        "late capture output missing"
    );
}
