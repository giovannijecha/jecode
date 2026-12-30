use crate::cancel::Cancellation;
#[cfg(all(windows, test))]
use std::process::Stdio;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

mod capture;
mod root;
mod supervise;
use capture::{Capture, Events, capture};
#[cfg(test)]
pub use root::Remaining;
pub use root::{RootExit, Watch};
#[cfg(windows)]
pub(crate) use windows::CREATE_NO_WINDOW;

pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    /// Input delivery failed after launch; the child's output and exit status remain available.
    pub input_error: Option<String>,
    pub timed_out: bool,
    #[cfg(test)]
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub stdout_truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug)]
pub struct RunError {
    pub started: bool,
    pub message: String,
}
impl From<String> for RunError {
    fn from(message: String) -> Self {
        Self {
            started: true,
            message,
        }
    }
}

/// Run a command inside its supervised boundary, bounding the bytes retained in `Output`.
pub fn run(
    command: &mut Command,
    input: Option<Vec<u8>>,
    timeout: impl Into<Option<Duration>>,
    output_limit: usize,
    cancellation: &Cancellation,
) -> Result<Output, String> {
    start(
        command,
        input,
        cancellation,
        CaptureOptions {
            limit: output_limit,
            spools: [None, None],
        },
    )
    .and_then(|started| started.supervise(timeout.into(), cancellation))
    .map_err(|error| error.message)
}

struct CaptureOptions {
    limit: usize,
    spools: [Option<crate::output::Spool>; 2],
}

/// Starts a logged command without waiting for it. `cancellation` applies only
/// while the supervised boundary launches; `Started::supervise` receives the
/// cancellation that owns the running process.
pub fn start_logged(
    command: &mut Command,
    cancellation: &Cancellation,
    spools: [crate::output::Spool; 2],
) -> Result<Started, RunError> {
    let [stdout, stderr] = spools;
    start(
        command,
        None,
        cancellation,
        CaptureOptions {
            // Output lives in the spools; nothing is kept in memory.
            limit: 0,
            spools: [Some(stdout), Some(stderr)],
        },
    )
}

/// A launched process inside its supervised boundary.
pub struct Started {
    child: Child,
    stdout: Arc<Mutex<Capture>>,
    stderr: Arc<Mutex<Capture>>,
    events: Events,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    #[cfg(windows)]
    completion: windows::Report,
    #[cfg(windows)]
    control: Option<std::fs::File>,
    #[cfg(unix)]
    owner: unix::Owner,
    started: Instant,
    watch: Watch,
}

fn start(
    command: &mut Command,
    input: Option<Vec<u8>>,
    cancellation: &Cancellation,
    options: CaptureOptions,
) -> Result<Started, RunError> {
    if cancellation.requested() {
        return Err(RunError {
            started: false,
            message: "Operation cancelled".into(),
        });
    }
    #[cfg(unix)]
    let unix::Spawned {
        mut child,
        stdout: child_stdout,
        writer,
        owner,
    } = unix::spawn(command, input, cancellation)?;
    #[cfg(windows)]
    let windows::Spawned {
        mut child,
        stdout: child_stdout,
        writer: stdin_writer,
        completion,
        control,
        watch,
    } = windows::spawn(command, input, cancellation)?;
    let started = Instant::now();
    let stdout = Arc::new(Mutex::new(Capture::default()));
    let stderr = Arc::new(Mutex::new(Capture::default()));
    let (sender, events) = mpsc::channel();
    let [stdout_spool, stderr_spool] = options.spools;
    capture(
        child_stdout,
        Arc::clone(&stdout),
        options.limit,
        sender.clone(),
        stdout_spool,
    );
    capture(
        child.stderr.take().unwrap(),
        Arc::clone(&stderr),
        options.limit,
        sender,
        stderr_spool,
    );
    #[cfg(windows)]
    let writer = Some(stdin_writer);
    // Unix observes its root directly: the guardian executes the command.
    #[cfg(unix)]
    let watch = Watch::default();
    Ok(Started {
        child,
        stdout,
        stderr,
        events: Events::new(events),
        writer,
        #[cfg(windows)]
        completion,
        #[cfg(windows)]
        control,
        #[cfg(unix)]
        owner,
        started,
        watch,
    })
}

#[cfg(all(test, windows))]
mod env_tests;
#[cfg(all(test, windows))]
mod stop_tests;
#[cfg(test)]
mod tests;
