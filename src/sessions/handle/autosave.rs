//! One autosave thread per session, started by its first background save.
//! It holds the session weakly between saves, so closing the conversation
//! still drops it and releases its lease.

use super::{Handle, Shared};
use std::{
    sync::{Arc, Condvar, Mutex, Weak},
    time::{Duration, Instant},
};

pub(super) const SAVE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Autosave {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    started: bool,
    save: Save,
    stopped: bool,
    on_complete: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    threads: usize,
}

#[derive(Default)]
enum Save {
    #[default]
    Idle,
    Requested,
    Writing,
    Finished(Result<(), String>),
}

impl State {
    /// Asks for one save, starting the thread on first use.
    fn request(&mut self, shared: &Arc<Shared>) -> Result<(), String> {
        if !self.started {
            let (autosave, shared) = (Arc::clone(&shared.autosave), Arc::downgrade(shared));
            std::thread::Builder::new()
                .name("jecode-autosave".into())
                .spawn(move || run(&autosave, &shared))
                .map_err(|error| format!("Could not start autosave: {error}"))?;
            self.started = true;
            #[cfg(test)]
            {
                self.threads += 1;
            }
        }
        self.save = Save::Requested;
        shared.autosave.ready.notify_one();
        Ok(())
    }
}

impl Autosave {
    pub fn stop(&self) {
        self.state.lock().unwrap().stopped = true;
        self.ready.notify_all();
    }

    #[cfg(test)]
    pub fn threads(&self) -> usize {
        self.state.lock().unwrap().threads
    }
}

impl Handle {
    pub(crate) fn on_autosave_complete(&self, notify: impl Fn() + Send + Sync + 'static) {
        self.0.autosave.state.lock().unwrap().on_complete = Some(Arc::new(notify));
    }

    /// In-flight disk work wakes the observer when it completes; it needs no timer.
    pub(crate) fn autosave_deadline(&self, now: Instant) -> Option<Instant> {
        match self.0.autosave.state.lock().unwrap().save {
            Save::Idle => self.dirty_save_deadline(),
            Save::Finished(_) => Some(now),
            Save::Requested | Save::Writing => None,
        }
    }

    fn dirty_save_deadline(&self) -> Option<Instant> {
        self.0
            .live
            .lock()
            .unwrap()
            .dirty
            .map(|since| since + SAVE_INTERVAL)
    }

    /// Poll the completed save and schedule a due save without waiting for disk I/O.
    pub fn flush_due_background(&self) -> Result<bool, String> {
        let mut state = self.0.autosave.state.lock().unwrap();
        match &mut state.save {
            Save::Finished(result) => {
                let result = std::mem::replace(result, Ok(()));
                state.save = Save::Idle;
                let dirty = self.dirty_save_deadline().is_some();
                if dirty {
                    result?;
                }
                return Ok(!dirty);
            }
            Save::Idle => {}
            Save::Requested | Save::Writing => return Ok(false),
        }
        if self
            .dirty_save_deadline()
            .is_some_and(|due| due <= Instant::now())
        {
            state.request(&self.0).inspect_err(|_| {
                // Starting the writer can fail too. Don't spin on an expired deadline.
                if let Some(since) = &mut self.0.live.lock().unwrap().dirty {
                    *since = Instant::now();
                }
            })?;
        }
        Ok(false)
    }
}

fn run(autosave: &Autosave, shared: &Weak<Shared>) {
    loop {
        {
            let mut state = autosave.state.lock().unwrap();
            while !matches!(state.save, Save::Requested) && !state.stopped {
                state = autosave.ready.wait(state).unwrap();
            }
            if state.stopped {
                return;
            }
            state.save = Save::Writing;
        }
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let result = Handle(shared).flush();
        let notify = {
            let mut state = autosave.state.lock().unwrap();
            state.save = Save::Finished(result);
            state.on_complete.clone()
        };
        if let Some(notify) = notify {
            notify();
        }
    }
}
