mod mode;
use super::{Geometry, Input};
use std::{
    fs::File,
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Terminal {
    pub input: Receiver<Input>,
    wake: SyncSender<Input>,
    wake_pending: Arc<AtomicBool>,
    pub size: (usize, usize),
    stopped: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    mode: mode::Mode,
}

impl Terminal {
    pub fn open() -> Result<Self, String> {
        if std::env::var("TERM").is_ok_and(|term| term == "dumb") {
            return Err("The TUI needs a VT terminal".into());
        }
        crate::tui::theme::choose_color_depth(|name| std::env::var_os(name));
        let mut tty = File::open("/dev/tty")
            .map_err(|error| format!("Could not open terminal input: {error}"))?;
        let stopped = Arc::new(AtomicBool::new(false));
        let token = stopped.clone();
        let (sender, input) = mpsc::sync_channel(16);
        let wake = sender.clone();
        let (reporter, reporting) = (sender.clone(), stopped.clone());
        let (mode, size) =
            mode::Mode::open(tty.try_clone().map_err(|e| e.to_string())?, move |next| {
                send(&reporter, &reporting, Input::Size(geometry(next)))
            })?;
        let reader = thread::spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            while !token.load(Ordering::Relaxed) {
                match tty.read(&mut buffer) {
                    Ok(0) => thread::sleep(Duration::from_millis(1)),
                    Ok(count) => {
                        if !send(&sender, &token, Input::Bytes(buffer[..count].to_vec())) {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        send(
                            &sender,
                            &token,
                            Input::Error(format!("Could not read terminal: {error}")),
                        );
                        break;
                    }
                }
            }
        });
        Ok(Self {
            input,
            wake,
            wake_pending: Arc::new(AtomicBool::new(false)),
            size,
            stopped,
            reader: Some(reader),
            mode,
        })
    }

    /// Posts at most one coalesced `Input::Wake` into the input channel.
    pub fn waker(&self) -> super::Waker {
        let wake = self.wake.clone();
        let pending = Arc::clone(&self.wake_pending);
        super::Waker::new(move || {
            if !pending.swap(true, Ordering::AcqRel) && wake.try_send(Input::Wake).is_err() {
                pending.store(false, Ordering::Release);
            }
        })
    }

    pub fn acknowledge_wake(&self) {
        self.wake_pending.store(false, Ordering::Release);
    }

    pub fn check(&mut self) -> Result<(), String> {
        self.mode.check()
    }
}

fn send(sender: &SyncSender<Input>, stopped: &AtomicBool, mut event: Input) -> bool {
    while !stopped.load(Ordering::Relaxed) {
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(pending)) => event = pending,
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

fn geometry(size: (usize, usize)) -> Geometry {
    Geometry {
        width: size.0,
        height: size.1,
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Join reads before the guardian restores canonical input and the shell.
        self.stopped.store(true, Ordering::Relaxed);
        self.mode.stop_reads();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod native_tests;
