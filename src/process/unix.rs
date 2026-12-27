use super::RunError;
use crate::cancel::Cancellation;
use std::fs::File;
use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod input;

pub(super) struct Spawned {
    pub child: Child,
    pub stdout: ChildStdout,
    pub writer: Option<JoinHandle<io::Result<()>>>,
    pub owner: Owner,
}

pub(super) struct Owner {
    control: Option<ChildStdin>,
    stop: Arc<AtomicBool>,
}

impl Owner {
    pub(super) fn signal_stop(&mut self) {
        if !self.stop.swap(true, Ordering::AcqRel)
            && let Some(control) = self.control.as_mut()
        {
            let _ = control.write_all(b"s");
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Only the owner holds this write end. No target inherits it.
        drop(self.control.take());
    }
}

pub(super) fn spawn(
    command: &Command,
    bytes: Option<Vec<u8>>,
    cancellation: &Cancellation,
) -> Result<Spawned, RunError> {
    let pipe = bytes.is_some().then(input::Pipe::open).transpose()?;
    let executable = crate::native::helper("process_unix").map_err(before_start)?;
    let mut helper = Command::new(executable);
    helper
        .arg("guard")
        .arg(
            pipe.as_ref()
                .map_or(std::path::Path::new("/dev/null"), |pipe| pipe.path()),
        )
        .arg(command.get_program())
        .args(command.get_args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(directory) = command.get_current_dir() {
        helper.current_dir(directory);
    }
    crate::redact::isolate_environment(&mut helper);
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            helper.env(key, value);
        } else {
            helper.env_remove(key);
        }
    }
    helper
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("SHELLOPTS")
        .env_remove("BASHOPTS");
    let mut child = helper
        .spawn()
        .map_err(|error| before_start(format!("Could not start Unix process guardian: {error}")))?;
    let owner = Owner {
        control: child.stdin.take(),
        stop: Arc::new(AtomicBool::new(false)),
    };
    let mut stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::sync_channel(1);
    let handshake = thread::spawn(move || {
        let mut header = [0; 6];
        let result = stdout.read_exact(&mut header).map(|_| header);
        let _ = sender.send((stdout, result));
    });
    let started = Instant::now();
    loop {
        match receiver.recv_timeout(Duration::from_millis(10)) {
            Ok((stdout, Ok(header))) if header == *b"READY\n" => {
                let _ = handshake.join();
                let writer = pipe.zip(bytes).map(|(pipe, bytes)| {
                    pipe.send(bytes, Arc::clone(&owner.stop), cancellation.clone())
                });
                return Ok(Spawned {
                    child,
                    stdout,
                    writer,
                    owner,
                });
            }
            Ok(_) => {
                let _ = terminate(&mut child);
                let _ = handshake.join();
                return Err(before_start("Could not start process: executable was not found or guardian initialization failed".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout)
                if started.elapsed() < Duration::from_secs(5) && !cancellation.requested() => {}
            Err(_) => {
                let _ = terminate(&mut child);
                let _ = handshake.join();
                return Err(before_start(if cancellation.requested() {
                    "Operation cancelled".into()
                } else {
                    "Unix process guardian did not initialize".into()
                }));
            }
        }
    }
}

fn before_start(message: String) -> RunError {
    RunError {
        started: false,
        message,
    }
}

pub(super) fn terminate(child: &mut Child) -> Result<(), String> {
    let group = child.id().to_string();
    // The root is killed below even when the group cleanup cannot start.
    let result = (|| {
        let mut cleanup = Command::new(crate::native::helper("process_unix")?);
        cleanup
            .args(["kill-group", &group])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut cleanup = cleanup
            .spawn()
            .map_err(|error| format!("Could not start process-group cleanup: {error}"))?;
        let started = Instant::now();
        let status = loop {
            match cleanup.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < Duration::from_secs(2) => {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => {
                    let _ = cleanup.kill();
                    let _ = cleanup.wait();
                    return Err("Process-group cleanup did not finish; outcome is unknown".into());
                }
                Err(error) => {
                    let _ = cleanup.kill();
                    let _ = cleanup.wait();
                    return Err(format!("Could not wait for process-group cleanup: {error}"));
                }
            }
        };
        if status.success() {
            return Ok(());
        }
        let mut details = String::new();
        if let Some(mut stderr) = cleanup.stderr.take() {
            let _ = stderr.read_to_string(&mut details);
        }
        if details.contains("No such process") {
            return Ok(());
        }
        Err(format!(
            "Process-group cleanup failed (exit {}): {}; outcome is unknown",
            status
                .code()
                .map_or("signal".into(), |code| code.to_string()),
            details.trim()
        ))
    })();
    if child.kill().is_ok() {
        let _ = child.wait();
    }
    result
}

pub(super) fn cleanup_receipt(receipt: &mut File, deadline: Instant) -> Result<(), String> {
    let mut byte = [0];
    loop {
        match receipt.read(&mut byte) {
            Ok(1) if byte[0] == 1 => return Ok(()),
            Ok(1) if byte[0] == 0 => {
                return Err("Unix PTY watcher could not confirm session cleanup".into());
            }
            Ok(1) => return Err("Unix PTY watcher cleanup receipt was invalid".into()),
            Ok(0) => return Err("Unix PTY watcher cleanup receipt was missing".into()),
            Ok(_) => unreachable!(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("Unix PTY watcher cleanup receipt timed out".into());
                }
                thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(error) => return Err(format!("Could not read Unix PTY cleanup receipt: {error}")),
        }
    }
}

#[cfg(test)]
mod tests;
