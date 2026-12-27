//! Own the lifetime and byte stream of the Windows replacement adapter.
use std::{
    io::{self, BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub(in crate::tools::files) struct StagedFile {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    remaining: u64,
    synced: bool,
}

impl StagedFile {
    pub(in crate::tools::files) fn create(
        path: &Path,
        existing: bool,
        len: u64,
    ) -> io::Result<Self> {
        let mut command =
            Command::new(crate::native::helper("file_replace").map_err(io::Error::other)?);
        command
            .arg(path)
            .arg(crate::disk::temporary_beside(path))
            .arg(if existing { "existing" } else { "new" })
            .arg(len.to_string())
            .creation_flags(crate::process::CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::auth::isolate_environment(&mut command);
        let mut child = command.spawn()?;
        let mut stage = Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            remaining: len,
            synced: false,
        };
        stage.receive()?;
        Ok(stage)
    }

    fn receive(&mut self) -> io::Result<()> {
        let mut status = String::new();
        self.output.read_line(&mut status)?;
        match status.trim_end_matches(['\r', '\n']) {
            "OK" => Ok(()),
            detail if detail.starts_with("ERR ") => Err(io::Error::other(detail[4..].to_owned())),
            _ => Err(io::Error::other(
                "The file replacement adapter ended without a valid status",
            )),
        }
    }

    pub(in crate::tools::files) fn sync_all(&mut self) -> io::Result<()> {
        if self.remaining != 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "The staged file is incomplete",
            ));
        }
        self.receive()?;
        self.synced = true;
        Ok(())
    }

    pub(in crate::tools::files) fn commit(mut self) -> io::Result<()> {
        if !self.synced {
            return Err(io::Error::other("The staged file was not synced"));
        }
        self.input.as_mut().unwrap().write_all(&[1])?;
        self.receive()?;
        if !self.child.wait()?.success() {
            return Err(io::Error::other(
                "The file replacement adapter exited unsuccessfully",
            ));
        }
        Ok(())
    }
}

impl Write for StagedFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Too many bytes for the staged file",
            ));
        }
        let written = self.input.as_mut().unwrap().write(data)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.input.as_mut().unwrap().flush()
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        // EOF without a commit tells the adapter to discard the open stage.
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests;
