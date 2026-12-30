use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};

pub(super) struct Mode {
    child: Child,
    control: Option<ChildStdin>,
    reports: Option<JoinHandle<()>>,
    tty: File,
    saved: String,
    /// The guardian reported READY, so it pushed and set the window title.
    entered: bool,
    title_enabled: bool,
}

pub(super) fn stty(tty: &File, arguments: &[&str]) -> Result<String, String> {
    let mut command = Command::new(crate::native::helper("terminal_unix")?);
    command
        .arg("mode")
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::from(tty.try_clone().map_err(|e| e.to_string())?))
        .stderr(Stdio::null());
    let output = crate::auth::isolate_environment(&mut command)
        .output()
        .map_err(|error| format!("Could not query native terminal settings: {error}"))?;
    if !output.status.success() {
        return Err("Could not access native terminal settings".into());
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|_| "Invalid native terminal settings".into())
}

/// `rows columns` as (width, height), when both are positive.
fn parse_size(text: &str) -> Option<(usize, usize)> {
    let mut values = text.split_whitespace().map(str::parse::<usize>);
    match (values.next(), values.next(), values.next()) {
        (Some(Ok(height)), Some(Ok(width)), None) if height > 0 && width > 0 => {
            Some((width, height))
        }
        _ => None,
    }
}

impl Mode {
    /// Starts the guardian. It returns the terminal's size and gives every later
    /// one to `report`, which returns false once nobody is listening.
    pub(super) fn open(
        tty: File,
        mut report: impl FnMut((usize, usize)) -> bool + Send + 'static,
    ) -> Result<(Self, (usize, usize)), String> {
        let saved = stty(&tty, &["-g"])?;
        // Windows Terminal passes WT_SESSION into WSL but supports setting a
        // title without the stack needed to restore it.
        let title_enabled = std::env::var_os("WT_SESSION").is_none();
        let mut command = Command::new(crate::native::helper("terminal_unix")?);
        command
            .arg("guard")
            .args(title_enabled.then_some("title"))
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = crate::auth::isolate_environment(&mut command)
            .spawn()
            .map_err(|error| format!("Could not start Unix terminal input: {error}"))?;
        let control = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        let reports = thread::spawn(move || {
            let mut output = BufReader::new(output);
            let mut line = String::new();
            let _ = output.read_line(&mut line);
            let _ = sender.send(std::mem::take(&mut line));
            // Ends with the guardian, which closes this pipe when it exits.
            while matches!(output.read_line(&mut line), Ok(count) if count > 0) {
                if parse_size(&line).is_some_and(|size| !report(size)) {
                    break;
                }
                line.clear();
            }
        });
        let mut mode = Self {
            child,
            control,
            reports: Some(reports),
            tty,
            saved,
            entered: false,
            title_enabled,
        };
        let line = receiver.recv_timeout(Duration::from_secs(5)).ok();
        let Some(measured) = line.as_deref().and_then(|line| line.strip_prefix("READY")) else {
            return Err("Unix terminal input did not initialize".into());
        };
        mode.entered = true;
        let size = parse_size(measured).ok_or("Could not measure terminal size")?;
        Ok((mode, size))
    }

    pub(super) fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            _ => Err("Unix terminal input closed".into()),
        }
    }

    pub(super) fn stop_reads(&self) {
        // A failed guardian may already have restored canonical (blocking) input.
        let _ = stty(&self.tty, &["-icanon", "min", "0", "time", "1"]);
    }

    #[cfg(test)]
    pub(super) fn close_for_fixture(&mut self) {
        self.child.kill().unwrap();
        let _ = self.child.wait().unwrap();
    }

    #[cfg(test)]
    pub(super) fn stop_for_fixture(&mut self) {
        assert!(
            Command::new("kill")
                .args(["-STOP", &self.child.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
    }
}

impl Drop for Mode {
    fn drop(&mut self) {
        // Closing, rather than writing, also works after a failed initialization.
        // Reap a stuck guardian before writing fallback escapes. Otherwise it
        // could resume after our pop and pop an enclosing application's title.
        drop(self.control.take());
        let status = crate::tui::terminal::wait_or_kill(&mut self.child, Duration::from_secs(2));
        let code = status.as_ref().ok().and_then(|s| s.code());
        // The guardian already wrote `leave` on normal exit, caught signals
        // (128 + sig), and exit 4 (only title-pop failed). Never write escapes
        // if startup failed before READY (`!self.entered`).
        let need_leave = self.entered
            && match &status {
                Ok(s) if s.success() => false,
                Ok(_) => !matches!(code, Some(4) | Some(128..)),
                Err(_) => true,
            };
        let need_title = self.title_enabled
            && (code == Some(4)
                || (self.entered
                    && (matches!(&status, Ok(s) if s.code().is_none()) || status.is_err())));
        if need_leave || need_title {
            let leave = if need_leave {
                crate::tui::terminal::LEAVE
            } else {
                ""
            };
            let restore = if need_title {
                crate::tui::terminal::RESTORE_TITLE
            } else {
                ""
            };
            let _ = write!(std::io::stdout(), "{leave}{restore}");
            let _ = std::io::stdout().flush();
        }
        if let Some(reports) = self.reports.take() {
            let _ = reports.join();
        }
        // A second restoration covers a killed or failed guardian as well.
        if let Err(error) = stty(&self.tty, &[&self.saved]) {
            eprintln!("Could not restore terminal settings: {error}");
        }
    }
}
