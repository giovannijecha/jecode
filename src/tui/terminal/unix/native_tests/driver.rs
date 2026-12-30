use crate::test_support::Directory;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod frames;
use frames::Frames;

pub(super) struct Pty {
    directory: Directory,
    child: Child,
    input: Option<ChildStdin>,
    output: Receiver<Vec<u8>>,
    reader: Option<JoinHandle<()>>,
    bytes: Vec<u8>,
    screen_offset: usize,
    frames: Frames,
    owner: Option<u32>,
    tty: Option<PathBuf>,
    /// Guided setup runs without entering the alternate screen.
    line_based: bool,
}

impl Pty {
    pub(super) fn new(case: &str) -> Self {
        Self::new_with_run(case, None)
    }

    pub(super) fn new_external(node: &Path, launcher: &Path) -> Self {
        let run = format!(
            "printf '\\nPTY_META|%s|%s\\n' \"$$\" \"$(tty)\"; exec {} {}",
            quote(node.to_str().unwrap()),
            quote(launcher.to_str().unwrap())
        );
        Self::new_with_run("npm-launcher", Some(run))
    }

    fn new_with_run(case: &str, external_run: Option<String>) -> Self {
        let directory = Directory::new();
        let startup = directory.path().join("unexpected-startup.sh");
        fs::write(&startup, "printf 'UNEXPECTED_BASH_ENV\\n'; exit 7\n").unwrap();
        let executable = quote(std::env::current_exe().unwrap().to_str().unwrap());
        let fixture = "tui::terminal::unix::native_tests::native_pty_fixture";
        let run = external_run.unwrap_or_else(|| {
            format!("{executable} --exact {fixture} --ignored --nocapture --test-threads=1")
        });
        let script = if case == "owner-death" {
            let terminal_helper = quote(
                crate::native::helper("terminal_unix")
                    .unwrap()
                    .to_str()
                    .unwrap(),
            );
            let release = quote(
                directory
                    .path()
                    .join("owner-mode-checked")
                    .to_str()
                    .unwrap(),
            );
            format!(
                "stty rows 24 cols 80; saved=$({terminal_helper} mode -g); printf '\\nPTY_OWNER_SAVED|%s\\n' \"$saved\"; {run}; while [ ! -f {release} ]; do sleep 0.1; done; printf '\\nPTY_OWNER_RESTORED\\n'"
            )
        } else if case == "npm-launcher" {
            format!("stty rows 24 cols 80; {run}")
        } else {
            format!("stty rows 24 cols 80; exec {run}")
        };
        let mut helper = Command::new("script");
        helper.args(["-qefc", &script, "/dev/null"]);
        helper
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .env_remove("WT_SESSION")
            .env("BASH_ENV", startup)
            .env("ENV", directory.path().join("unused-env.sh"))
            .env("JECODE_TUI_FIXTURE", directory.path())
            .env("JECODE_TUI_CASE", case)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if case == "wt-session" {
            helper.env("WT_SESSION", "fixture-session");
        }
        if case == "palette" {
            // Exercise the 256-colour fallback regardless of the host terminal.
            helper.env_remove("TERM_PROGRAM");
            for name in [
                "COLORTERM",
                "WT_SESSION",
                "KONSOLE_VERSION",
                "KITTY_WINDOW_ID",
                "ALACRITTY_WINDOW_ID",
                "VTE_VERSION",
            ] {
                helper.env_remove(name);
            }
        } else {
            helper.env("COLORTERM", "truecolor");
        }
        if case == "npm-launcher" {
            let home = directory.path().join("home");
            let settings =
                crate::config::Settings::new("isolated-fixture-key".into(), "fixture/model".into())
                    .unwrap();
            crate::config::Store::new(home.clone())
                .save(&settings)
                .unwrap();
            helper.env("JECODE_HOME", home);
        }
        helper.current_dir(directory.path());
        if case.starts_with("startup-") {
            helper.env("JECODE_HOME", directory.path());
        }
        if case == "npm-launcher" || case.starts_with("startup-") {
            helper
                .env_remove("OPENROUTER_API_KEY")
                .env_remove("OPENROUTER_MODEL");
        }
        let mut child = helper
            .spawn()
            .expect("native PTY checks require the system script tool");
        let input = child.stdin.take();
        let mut pipe = child.stdout.take().unwrap();
        let (sender, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if sender.send(buffer[..count].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            directory,
            child,
            input,
            output,
            reader: Some(reader),
            bytes: vec![],
            screen_offset: 0,
            frames: Frames::new(),
            owner: None,
            tty: None,
            line_based: matches!(
                case,
                "startup-setup-empty"
                    | "startup-setup-fresh"
                    | "startup-fresh"
                    | "startup-unconfigured-prompt"
            ),
        }
    }

    pub(super) fn directory(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn send(&mut self, bytes: &[u8]) {
        self.input.as_mut().unwrap().write_all(bytes).unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
    }

    pub(super) fn mark(&self) -> usize {
        plain(&self.bytes).len()
    }

    fn poll(&mut self) {
        if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(20)) {
            self.bytes.extend(bytes);
            self.update_screen();
            assert!(
                self.bytes.len() <= 4 * 1024 * 1024,
                "PTY output exceeded fixture limit"
            );
            if self.owner.is_none() {
                let text = String::from_utf8_lossy(&self.bytes);
                // A read can end inside the line, which would leave a truncated path.
                if let Some(line) = text
                    .split_inclusive('\n')
                    .find(|line| line.starts_with("PTY_META|") && line.ends_with('\n'))
                {
                    let fields: Vec<_> = line.trim().split('|').collect();
                    if fields.len() == 3 {
                        self.owner = fields[1].parse().ok().filter(|pid| *pid > 1);
                        self.tty = Some(PathBuf::from(fields[2]));
                    }
                }
            }
        }
    }

    fn update_screen(&mut self) {
        self.frames.push(&self.bytes[self.screen_offset..]);
        self.screen_offset = self.bytes.len();
    }

    /// Wait for a completed repaint, then inspect only the current terminal cells.
    pub(super) fn wait_screen(&mut self, required: &str, absent: &str) {
        let at = Instant::now();
        let before = self.frames.complete;
        loop {
            let screen = self.frames.screen.visible();
            if self.frames.complete > before
                && screen.contains(required)
                && !screen.contains(absent)
            {
                return;
            }
            assert!(
                at.elapsed() < Duration::from_secs(10),
                "PTY screen did not show {required:?} without {absent:?}:\n{screen}"
            );
            self.poll();
        }
    }

    pub(super) fn wait(&mut self, text: &str) -> usize {
        self.wait_after(text, 0)
    }

    pub(super) fn wait_after(&mut self, text: &str, start: usize) -> usize {
        let at = Instant::now();
        loop {
            let visible = plain(&self.bytes);
            if let Some(offset) = visible[start..]
                .windows(text.len())
                .position(|bytes| bytes == text.as_bytes())
            {
                return start + offset + text.len();
            }
            assert!(
                at.elapsed() < Duration::from_secs(10),
                "PTY did not show {text:?}: {}",
                String::from_utf8_lossy(&self.bytes)
            );
            self.poll();
        }
    }

    /// Everything the terminal has received, escape sequences included.
    pub(super) fn raw(&self) -> &[u8] {
        &self.bytes
    }

    /// Number of cells with a painted background in the latest complete frame.
    pub(super) fn painted_cells(&self) -> usize {
        self.frames.screen.painted().len()
    }

    pub(super) fn wait_raw(&mut self, expected: &[u8], start: usize) -> usize {
        let at = Instant::now();
        loop {
            if let Some(offset) = self.bytes[start..]
                .windows(expected.len())
                .position(|bytes| bytes == expected)
            {
                return start + offset + expected.len();
            }
            assert!(
                at.elapsed() < Duration::from_secs(10),
                "PTY did not send {:?}: {}",
                String::from_utf8_lossy(expected),
                String::from_utf8_lossy(&self.bytes)
            );
            self.poll();
        }
    }

    pub(super) fn ensure_no_text(&self, text: &str, start: usize) {
        let visible = plain(&self.bytes);
        assert!(
            !visible[start..]
                .windows(text.len())
                .any(|bytes| bytes == text.as_bytes()),
            "PTY showed {text:?}"
        );
    }

    /// Takes output that already arrived, so that the next wait sees only new bytes.
    pub(super) fn drain(&mut self) {
        while let Ok(bytes) = self.output.try_recv() {
            self.bytes.extend(bytes);
        }
        self.update_screen();
    }

    /// Waits until the terminal has received more than `seen` bytes.
    pub(super) fn wait_for_output(&mut self, seen: usize) {
        let at = Instant::now();
        while self.bytes.len() <= seen {
            assert!(
                at.elapsed() < Duration::from_secs(10),
                "PTY stopped responding"
            );
            self.poll();
        }
    }

    pub(super) fn wait_file(&mut self, name: &str) {
        let at = Instant::now();
        while !self.directory.path().join(name).exists() {
            assert!(
                at.elapsed() < Duration::from_secs(10),
                "Native command did not start: {}",
                String::from_utf8_lossy(&self.bytes)
            );
            self.poll();
        }
    }

    pub(super) fn resize(&mut self, columns: usize, rows: usize) {
        let tty = File::open(self.tty.as_ref().unwrap()).unwrap();
        assert!(
            Command::new("stty")
                .args(["rows", &rows.to_string(), "cols", &columns.to_string()])
                .stdin(Stdio::from(tty))
                .status()
                .unwrap()
                .success()
        );
        self.frames.screen.resize(columns, rows);
        let at = Instant::now();
        while at.elapsed() < Duration::from_millis(350) {
            self.poll();
        }
    }

    pub(super) fn kill_owner(&mut self) {
        assert!(
            Command::new("kill")
                .args(["-KILL", &self.owner.unwrap().to_string()])
                .status()
                .unwrap()
                .success()
        );
        self.owner = None;
    }

    /// Sends a quit key and finishes. A turn that has just shown its answer may still
    /// be closing, in which case the TUI asks first; this accepts that question.
    pub(super) fn quit_with(&mut self, keys: &[u8], marker: &str) {
        let start = self.mark();
        self.send(keys);
        let question = b"Stop it and quit?";
        let at = Instant::now();
        let mut answered = false;
        while at.elapsed() < Duration::from_secs(10) {
            let visible = plain(&self.bytes);
            let shown = |text: &[u8]| visible[start..].windows(text.len()).any(|b| b == text);
            if shown(marker.as_bytes()) {
                break;
            }
            if !answered && shown(question) {
                self.send(b"\r");
                answered = true;
            }
            self.poll();
        }
        self.finish(marker);
    }

    pub(super) fn finish(&mut self, marker: &str) {
        if marker == "PTY_OWNER_RESTORED" {
            let tty = File::open(self.tty.as_ref().unwrap()).unwrap();
            let output = String::from_utf8_lossy(&self.bytes);
            let saved = output
                .lines()
                .find_map(|line| line.trim().strip_prefix("PTY_OWNER_SAVED|"))
                .expect("owner-death fixture omitted saved terminal mode");
            let at = Instant::now();
            loop {
                let restored = super::super::mode::stty(&tty, &["-g"]).unwrap();
                if restored == saved {
                    break;
                }
                assert!(
                    at.elapsed() < Duration::from_secs(3),
                    "owner death did not restore terminal mode: restored {restored:?}, saved {saved:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
            fs::write(self.directory.path().join("owner-mode-checked"), "").unwrap();
        }
        if !marker.is_empty() {
            self.wait(marker);
        }
        drop(self.input.take());
        let at = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "Native PTY exited {status}");
                break;
            }
            assert!(
                at.elapsed() < Duration::from_secs(3),
                "Native PTY did not exit"
            );
            self.poll();
        }
        self.owner = None;
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
        while let Ok(bytes) = self.output.try_recv() {
            self.bytes.extend(bytes);
        }
        self.update_screen();
        assert!(!String::from_utf8_lossy(&self.bytes).contains("UNEXPECTED_BASH_ENV"));
        let entered = self
            .bytes
            .windows(8)
            .filter(|bytes| *bytes == b"\x1b[?1049h")
            .count();
        let left = self
            .bytes
            .windows(8)
            .filter(|bytes| *bytes == b"\x1b[?1049l")
            .count();
        if marker != "SETUP_NATIVE_DONE" && !self.line_based {
            assert!(
                entered > 0 && entered == left,
                "alternate screen was not restored ({entered} entries, {left} exits)"
            );
            // Each session saves the title, sets Jecode and restores it once.
            if marker == "PTY_STOPPED_GUARDIAN_RECOVERED" {
                assert_eq!(title_events(&self.bytes), "PPSRR");
            } else if marker == "PTY_WT_SESSION_TITLE_UNTOUCHED" {
                assert_eq!(title_events(&self.bytes), "");
            } else {
                assert_eq!(title_events(&self.bytes), "PSR".repeat(entered));
            }
        } else {
            assert_eq!(entered, 0, "guided setup entered the alternate screen");
            assert_eq!(left, 0, "guided setup left an unused alternate screen");
            assert_eq!(
                title_events(&self.bytes),
                "",
                "line-based output set a title"
            );
        }
        assert!(!self.bytes.windows(4).any(|bytes| bytes == b"\x1b[3J"));
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            let _ = Command::new("kill")
                .args(["-KILL", &owner.to_string()])
                .status();
        }
        drop(self.input.take());
        let at = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && at.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The guardian's title protocol in order: `P` saves the title on the
/// terminal's stack, `S` sets Jecode and `R` restores the saved title.
fn title_events(bytes: &[u8]) -> String {
    let events: [(&[u8], char); 3] = [
        (b"\x1b[22;2t", 'P'),
        (b"\x1b]2;Jecode\x07", 'S'),
        (b"\x1b[23;2t", 'R'),
    ];
    (0..bytes.len())
        .filter_map(|index| {
            events
                .iter()
                .find(|(sequence, _)| bytes[index..].starts_with(sequence))
                .map(|(_, event)| *event)
        })
        .collect()
}

fn plain(bytes: &[u8]) -> Vec<u8> {
    let mut visible = vec![];
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"\x1b[") {
            index += 2;
            while index < bytes.len() && !(0x40..=0x7e).contains(&bytes[index]) {
                index += 1;
            }
            index += 1;
        } else {
            visible.push(bytes[index]);
            index += 1;
        }
    }
    visible
}
