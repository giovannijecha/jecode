//! Portable input process substitution backed by files scoped to the consumer.

use super::{Io, Shell};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_INPUT: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(super) struct CapturedInputs(Vec<PathBuf>);

impl CapturedInputs {
    pub(super) fn capture(
        &mut self,
        shell: &Shell,
        source: &str,
        io: &Io,
    ) -> Result<String, String> {
        let directory = shell
            .variables
            .get("JECODE_TMP")
            .or_else(|| shell.variables.get("TMPDIR"))
            .map_or_else(std::env::temp_dir, |path| shell.path(path));
        let (path, mut file) = open_input(&directory).map_err(capture_error)?;
        self.0.push(path.clone());
        let mut command = shell.subshell_command(source, io)?;
        let mut producer = command
            .stdout(Stdio::piped())
            .spawn()
            .map_err(capture_error)?;
        drop(command);
        let mut stdout = producer.stdout.take().expect("piped producer stdout");
        let copied = io::copy(&mut stdout, &mut file);
        drop(stdout);
        if copied.is_err() {
            let _ = producer.kill();
        }
        let status = producer.wait();
        // The producer's exit belongs to its subshell. The consumer gets its
        // complete bytes and determines the status of the outer command.
        copied.and(status.map(|_| ())).map_err(capture_error)?;
        Ok(path.to_string_lossy().into_owned())
    }
}

impl Drop for CapturedInputs {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn open_input(directory: &Path) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    for _ in 0..100 {
        let sequence = NEXT_INPUT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "jecode-input-{}-{sequence}.tmp",
            std::process::id()
        ));
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate an input file",
    ))
}

fn capture_error(error: io::Error) -> String {
    format!("input process substitution: {error}")
}
