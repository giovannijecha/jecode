//! Reusable native HTTP adapters, one per request in flight. Each provider or web
//! request reuses an adapter and its open connections when possible. An
//! adapter stopped by cancellation, a deadline or its observer is discarded.

use super::adapter::{Adapter, Frame};
use crate::cancel::Cancellation;
use crate::process::Output;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// More only happens during a burst of parallel collaborators, and each idle
/// adapter is a process.
const MAX_IDLE: usize = 4;
/// Frames wake the loop at once; the interval bounds how late cancellation and
/// deadlines are noticed.
const POLL: Duration = Duration::from_millis(10);

static SHARED: Pool = Pool::new();

pub(super) struct Pool {
    idle: Mutex<Vec<Adapter>>,
}

pub(super) struct Limits {
    pub timeout: Option<Duration>,
    pub idle: Option<Duration>,
    pub output: usize,
}

impl Limits {
    pub(super) fn frame_wait(&self, elapsed: Duration, silent: Duration) -> Duration {
        let mut wait = POLL;
        if let Some(timeout) = self.timeout {
            wait = wait.min(timeout.saturating_sub(elapsed));
        }
        if let Some(idle) = self.idle {
            wait = wait.min(idle.saturating_sub(silent));
        }
        wait
    }
}

enum Outcome {
    /// The adapter ended before it had the request, as an idle exit does.
    Unstarted,
    Reusable(Output),
    Discard(Result<Output, String>),
}

pub(super) fn run(
    input: Vec<u8>,
    limits: Limits,
    cancellation: &Cancellation,
    observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<Output, String> {
    SHARED.run(input, limits, cancellation, observer)
}

impl Pool {
    pub(super) const fn new() -> Self {
        Self {
            idle: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn run(
        &self,
        input: Vec<u8>,
        limits: Limits,
        cancellation: &Cancellation,
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<Output, String> {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        let input = Arc::new(input);
        // Sending again is safe: an adapter that never accepted sent nothing.
        // Start a fresh adapter on retry so stale idle handles cannot exhaust both tries.
        for attempt in 0..2 {
            let mut adapter = if attempt == 0 {
                self.acquire()?
            } else {
                Adapter::start(&[])?
            };
            match exchange(&mut adapter, &input, &limits, cancellation, observer) {
                Outcome::Unstarted => adapter.stop(),
                Outcome::Reusable(output) => {
                    self.release(adapter);
                    return Ok(output);
                }
                Outcome::Discard(result) => {
                    adapter.stop();
                    return result;
                }
            }
        }
        Err("The native HTTP adapter stopped before accepting the request".into())
    }

    fn acquire(&self) -> Result<Adapter, String> {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        // The newest adapter holds the connections most likely to still be open.
        while let Some(mut adapter) = idle.pop() {
            if adapter.alive() {
                return Ok(adapter);
            }
            adapter.stop();
        }
        drop(idle);
        Adapter::start(&[])
    }

    fn release(&self, adapter: Adapter) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        if idle.len() < MAX_IDLE {
            idle.push(adapter);
        } else {
            drop(idle);
            adapter.stop();
        }
    }

    #[cfg(test)]
    pub(super) fn idle_ids(&self) -> Vec<u32> {
        self.idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(Adapter::id)
            .collect()
    }

    /// Ends the idle adapters as their idle exit does, leaving stale handles.
    #[cfg(test)]
    pub(super) fn exit_idle_for_test(&self) {
        for adapter in self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter_mut()
        {
            adapter.exit_for_test();
        }
    }
}

fn exchange(
    adapter: &mut Adapter,
    input: &Arc<Vec<u8>>,
    limits: &Limits,
    cancellation: &Cancellation,
    observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Outcome {
    let Some(delivery) = adapter.deliver(Arc::clone(input)) else {
        return Outcome::Unstarted;
    };
    let started = Instant::now();
    let mut last_activity = started;
    let mut accepted = false;
    // The first data frame is the complete response head. WinHTTP already
    // returns header text; the Linux adapter forwards the raw header octets.
    let mut raw_head = cfg!(target_os = "linux");
    let mut report = Report::new(limits.output);
    while !cancellation.requested() {
        // A zero wait still receives queued frames. Only inactivity yields to
        // them: cancellation and the overall deadline win even during a poll.
        let wait = limits.frame_wait(started.elapsed(), last_activity.elapsed());
        let frame = adapter.frames.recv_timeout(wait);
        if cancellation.requested() {
            break;
        }
        if limits
            .timeout
            .is_some_and(|limit| started.elapsed() >= limit)
        {
            report.timed_out = true;
            return Outcome::Discard(Ok(report.finish(None, Vec::new())));
        }
        match frame {
            Ok(Frame::Accepted) => accepted = true,
            Ok(Frame::Data(bytes)) => {
                let bytes = if std::mem::take(&mut raw_head) {
                    utf8_response_head(bytes)
                } else {
                    bytes
                };
                report.keep(&bytes);
                if let Err(error) = observer(&bytes) {
                    return Outcome::Discard(Err(error));
                }
                last_activity = Instant::now();
            }
            Ok(frame @ (Frame::End(_) | Frame::RetryableEnd(_))) => {
                // The whole request arrived before `Accepted`, so its delivery
                // is complete unless the adapter broke the pipe.
                let healthy = adapter.recover(delivery);
                let (message, code) = match frame {
                    Frame::End(message) => {
                        let code = i32::from(!message.is_empty());
                        (message, code)
                    }
                    Frame::RetryableEnd(message) => (message, 2),
                    _ => unreachable!(),
                };
                let output = report.finish(Some(code), message);
                // Permanent parse/protocol failures (`code == 1`) may leave the adapter exiting.
                return if healthy && code != 1 {
                    Outcome::Reusable(output)
                } else {
                    Outcome::Discard(Ok(output))
                };
            }
            Err(RecvTimeoutError::Timeout) if wait.is_zero() => {
                report.timed_out = true;
                return Outcome::Discard(Ok(report.finish(None, Vec::new())));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) if !accepted => return Outcome::Unstarted,
            Err(RecvTimeoutError::Disconnected) => {
                let message = b"Native HTTP adapter stopped during the request".to_vec();
                return Outcome::Discard(Ok(report.finish(Some(2), message)));
            }
        }
    }
    report.cancelled = true;
    Outcome::Discard(Ok(report.finish(None, Vec::new())))
}

fn utf8_response_head(bytes: Vec<u8>) -> Vec<u8> {
    if std::str::from_utf8(&bytes).is_ok() {
        return bytes;
    }
    // HTTP allows opaque high bytes in field values. Map legacy octets to
    // Unicode as Latin-1 without reinterpreting already valid UTF-8 lines.
    let mut text = String::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        match std::str::from_utf8(line) {
            Ok(line) => text.push_str(line),
            Err(_) => text.extend(line.iter().copied().map(char::from)),
        }
    }
    text.into_bytes()
}

/// The bounded `Output` of one exchange; the observer sees every byte.
struct Report {
    retained: Vec<u8>,
    limit: usize,
    total: usize,
    truncated: bool,
    timed_out: bool,
    cancelled: bool,
}

impl Report {
    fn new(limit: usize) -> Self {
        Self {
            retained: Vec::new(),
            limit,
            total: 0,
            truncated: false,
            timed_out: false,
            cancelled: false,
        }
    }

    fn keep(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len());
        let keep = bytes
            .len()
            .min(self.limit.saturating_sub(self.retained.len()));
        self.retained.extend_from_slice(&bytes[..keep]);
        self.truncated |= keep < bytes.len();
    }

    fn finish(self, exit_code: Option<i32>, stderr: Vec<u8>) -> Output {
        Output {
            stdout: self.retained,
            stderr_bytes: stderr.len(),
            stderr,
            exit_code,
            input_error: None,
            timed_out: self.timed_out,
            #[cfg(test)]
            stdout_bytes: self.total,
            stdout_truncated: self.truncated,
            cancelled: self.cancelled,
        }
    }
}
