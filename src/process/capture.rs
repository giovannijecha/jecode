//! Output capture threads for supervised commands.

use std::io::Read;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Capture {
    pub(super) bytes: Vec<u8>,
    pub(super) truncated: bool,
    pub(super) error: Option<String>,
    pub(super) total_bytes: usize,
}

/// The supervising loop's view of both capture threads.
pub(super) struct Events {
    receiver: mpsc::Receiver<()>,
    finished: usize,
}

impl Events {
    pub(super) fn new(receiver: mpsc::Receiver<()>) -> Self {
        Self {
            receiver,
            finished: 0,
        }
    }

    /// Takes every completion already sent, without waiting.
    pub(super) fn collect(&mut self) {
        while self.receiver.try_recv().is_ok() {
            self.finished += 1;
        }
    }

    /// Waits up to `timeout` for a stream to end, so completion is handled
    /// immediately rather than waiting for the next poll.
    pub(super) fn wait(&mut self, timeout: Duration) {
        match self.receiver.recv_timeout(timeout) {
            Ok(()) => self.finished += 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Both streams have ended; only the process state is left to poll.
            Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(timeout),
        }
    }

    pub(super) fn readers_finished(&self) -> bool {
        self.finished >= 2
    }
}

/// Signals completion when the capture thread ends, including by panic.
struct Finish(mpsc::Sender<()>);

impl Drop for Finish {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

pub(super) fn capture(
    mut reader: impl Read + Send + 'static,
    output: Arc<Mutex<Capture>>,
    limit: usize,
    events: mpsc::Sender<()>,
    mut spool: Option<crate::output::Spool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let _finish = Finish(events);
        let mut buffer = [0; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    if let Some(spool) = &mut spool
                        && let Err(error) = spool.finish()
                    {
                        output.lock().unwrap().error = Some(error.to_string());
                    }
                    break;
                }
                Ok(length) => {
                    if let Some(spool) = &mut spool
                        && let Err(error) = spool.write(&buffer[..length])
                    {
                        output.lock().unwrap().error = Some(error.to_string());
                        break;
                    }
                    let mut output = output.lock().unwrap();
                    output.total_bytes = output.total_bytes.saturating_add(length);
                    let keep = length.min(limit.saturating_sub(output.bytes.len()));
                    if keep > 0 {
                        output.bytes.extend_from_slice(&buffer[..keep]);
                    }
                    output.truncated |= keep < length;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    output.lock().unwrap().error = Some(error.to_string());
                    break;
                }
            }
        }
    })
}
