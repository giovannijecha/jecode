#[cfg(test)]
mod fixtures;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::Terminal;
#[cfg(windows)]
pub use windows::Terminal;

#[derive(Debug, Clone, Copy)]
pub struct Key {
    pub code: u16,
    pub modifiers: u8,
    pub character: u16,
}
impl Key {
    pub fn ctrl(self) -> bool {
        self.modifiers & 4 != 0
    }
    pub fn shift(self) -> bool {
        self.modifiers & 2 != 0
    }
    pub fn alt(self) -> bool {
        self.modifiers & 1 != 0
    }
}

#[derive(Debug)]
pub enum Input {
    /// A native key, or Escape after the background probe resolved its prefix.
    Key(Key),
    #[cfg(any(windows, test))]
    Paste(Vec<u16>),
    #[cfg(any(windows, test))]
    PasteOverflow,
    #[cfg(any(windows, test))]
    Scroll(i16),
    /// Saved input, output and code page modes, and the saved title as
    /// comma-separated UTF-16 units (`-` when the adapter left the title alone).
    #[cfg(windows)]
    Modes(u32, u32, u32, String),
    #[cfg(windows)]
    NativeBackground(u8, u8, u8),
    #[cfg(unix)]
    Bytes(Vec<u8>),
    Size(Geometry),
    Error(String),
    /// Another thread has work for the loop, such as agent events.
    Wake,
}

/// Wakes the input loop from another thread, as terminal input would.
#[derive(Clone)]
pub struct Waker(std::sync::Arc<dyn Fn() + Send + Sync>);

impl Waker {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(wake))
    }

    pub fn wake(&self) {
        (self.0)();
    }
}

#[cfg(unix)]
pub(super) const LEAVE: &str =
    "\x1b[0m\x1b[?2026l\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[<u\x1b[?1049l\x1b[?25h";
#[cfg(windows)]
pub(super) const LEAVE: &str =
    "\x1b[0m\x1b[?2026l\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?1049l\x1b[?25h";

/// Pops the window title the Unix guardian pushed before setting `Jecode`.
#[cfg(unix)]
pub(super) const RESTORE_TITLE: &str = "\x1b[23;2t";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
}

/// Waits up to `timeout` for a terminal guardian child to exit gracefully,
/// killing it if it hangs before reaping and returning its exit status.
pub(super) fn wait_or_kill(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::ExitStatus> {
    let started = std::time::Instant::now();
    while matches!(child.try_wait(), Ok(None)) && started.elapsed() < timeout {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    child.wait()
}
