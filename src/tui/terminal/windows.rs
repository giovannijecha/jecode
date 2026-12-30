use super::{Geometry, Input};
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static NEXT_CHANNEL: AtomicU64 = AtomicU64::new(0);

pub struct Terminal {
    pub input: Receiver<Input>,
    wake: Sender<Input>,
    wake_pending: Arc<AtomicBool>,
    pub size: (usize, usize),
    control: ChildStdin,
    child: Child,
    reader: Option<JoinHandle<()>>,
    modes: Option<(u32, u32, u32, String)>,
}

impl Terminal {
    pub fn open() -> Result<Self, String> {
        let name = format!(
            "jecode-terminal-{}-{}",
            std::process::id(),
            NEXT_CHANNEL.fetch_add(1, Ordering::Relaxed)
        );
        let mut command = Command::new(crate::native::helper("terminal")?);
        command
            .arg(&name)
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null());
        let mut child = crate::redact::isolate_environment(&mut command)
            .spawn()
            .map_err(|error| format!("Could not start Windows terminal input: {error}"))?;
        let started = Instant::now();
        let channel = loop {
            match OpenOptions::new()
                .read(true)
                .open(format!(r"\\.\pipe\{name}"))
            {
                Ok(file) => break file,
                Err(_)
                    if started.elapsed() < Duration::from_secs(5)
                        && matches!(child.try_wait(), Ok(None)) =>
                {
                    // The adapter creates its pipe after .NET starts; a short
                    // interval avoids adding most of a poll period to startup.
                    thread::sleep(Duration::from_millis(2))
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Could not connect Windows terminal input: {error}"));
                }
            }
        };
        let reader_file = channel;
        let control = child.stdin.take().unwrap();
        let (sender, input) = mpsc::channel();
        let wake = sender.clone();
        let reader = thread::spawn(move || {
            for line in BufReader::new(reader_file).lines() {
                let event = match line {
                    Ok(line) => parse(&line),
                    Err(error) => Input::Error(format!("Could not read terminal input: {error}")),
                };
                if sender.send(event).is_err() {
                    break;
                }
            }
        });
        let mut terminal = Self {
            input,
            wake,
            wake_pending: Arc::new(AtomicBool::new(false)),
            size: (80, 24),
            control,
            child,
            reader: Some(reader),
            modes: None,
        };
        // The adapter enables VT output before its first size event. Do not draw sooner.
        match terminal.input.recv_timeout(Duration::from_secs(5)) {
            Ok(Input::Modes(input, output, code_page, title)) => {
                terminal.modes = Some((input, output, code_page, title))
            }
            Ok(Input::Error(error)) => return Err(error),
            _ => return Err("Windows terminal modes did not initialize".into()),
        }
        match terminal.input.recv_timeout(Duration::from_secs(5)) {
            Ok(Input::Size(size)) => {
                terminal.size = (size.width, size.height);
            }
            Ok(Input::Error(error)) => return Err(error),
            _ => return Err("Windows terminal input did not initialize".into()),
        }
        Ok(terminal)
    }

    /// Posts at most one coalesced `Input::Wake` into the input channel.
    pub fn waker(&self) -> super::Waker {
        let wake = self.wake.clone();
        let pending = Arc::clone(&self.wake_pending);
        super::Waker::new(move || {
            if !pending.swap(true, Ordering::AcqRel) {
                let _ = wake.send(Input::Wake);
            }
        })
    }

    pub fn acknowledge_wake(&self) {
        self.wake_pending.store(false, Ordering::Release);
    }

    pub fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            _ => Err("Windows terminal input closed".into()),
        }
    }

    #[cfg(test)]
    fn close_for_fixture(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
    fn restore_modes(&self) {
        let Some((input, output, code_page, title)) = &self.modes else {
            return;
        };
        let Ok(executable) = crate::native::helper("terminal") else {
            return;
        };
        let mut command = Command::new(executable);
        command
            .args([
                "restore".into(),
                input.to_string(),
                output.to_string(),
                code_page.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null());
        let Ok(mut child) = crate::auth::isolate_environment(&mut command).spawn() else {
            eprintln!("Could not restore Windows console modes.");
            return;
        };
        // A full console title can exceed the command-line limit once encoded.
        // Feed it on a pipe while retaining the existing recovery deadline.
        let mut input = child.stdin.take().unwrap();
        let title = title.clone();
        let writer = thread::spawn(move || writeln!(input, "{title}"));
        let restored = matches!(
            super::wait_or_kill(&mut child, Duration::from_secs(5)),
            Ok(status) if status.success()
        );
        let sent = writer.join().is_ok_and(|result| result.is_ok());
        if restored && sent {
            return;
        }
        let _ = write!(io::stdout(), "{}", super::LEAVE);
        let _ = io::stdout().flush();
        eprintln!("Could not restore Windows console modes.");
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.control.write_all(b"S");
        let failed = !matches!(
            super::wait_or_kill(&mut self.child, Duration::from_secs(2)),
            Ok(status) if status.success()
        );
        if failed {
            self.restore_modes();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn parse(line: &str) -> Input {
    let fields: Vec<_> = line.split('|').collect();
    match fields.as_slice() {
        ["I", "overflow"] => Input::PasteOverflow,
        ["R", input, output, code_page, title] => {
            let title_units = title.is_empty()
                || *title == "-"
                || title.split(',').all(|unit| unit.parse::<u16>().is_ok());
            match (input.parse(), output.parse(), code_page.parse()) {
                (Ok(input), Ok(output), Ok(code_page)) if title_units => {
                    Input::Modes(input, output, code_page, title.to_string())
                }
                _ => Input::Error("Invalid console modes".into()),
            }
        }
        ["B", red, green, blue] => match (red.parse(), green.parse(), blue.parse()) {
            (Ok(red), Ok(green), Ok(blue)) => Input::NativeBackground(red, green, blue),
            _ => Input::Error("Invalid console background".into()),
        },
        ["W", amount] => match amount.parse() {
            Ok(amount) => Input::Scroll(amount),
            Err(_) => Input::Error("Invalid console wheel event".into()),
        },
        ["P", text] => {
            let units: Result<Vec<u16>, _> = text.split(',').map(str::parse).collect();
            match units {
                Ok(units) => Input::Paste(units),
                Err(_) => Input::Error("Invalid console paste".into()),
            }
        }
        ["S", width, height] => match (width.parse(), height.parse()) {
            (Ok(width), Ok(height)) if width > 0 && height > 0 => {
                Input::Size(Geometry { width, height })
            }
            _ => Input::Error("Invalid console size".into()),
        },
        ["K", code, modifiers, character] => {
            match (code.parse(), modifiers.parse(), character.parse()) {
                (Ok(code), Ok(modifiers), Ok(character)) => Input::Key(super::Key {
                    code,
                    modifiers,
                    character,
                }),
                _ => Input::Error("Invalid console key".into()),
            }
        }
        _ => Input::Error(
            line.strip_prefix("E|")
                .unwrap_or("Invalid terminal event")
                .into(),
        ),
    }
}

#[cfg(test)]
mod measurement_tests;
#[cfg(test)]
mod native_tests;

#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
