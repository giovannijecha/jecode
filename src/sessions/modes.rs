//! The live conversation mode and its durable selection.
use super::Handle;
use crate::{export::Archive, mode::Mode};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
struct State {
    default: Mode,
    session: Option<(Archive, Handle)>,
}

#[derive(Clone, Default)]
pub struct Modes {
    // Projection reads the mode while holding history. Never wait for a
    // journal writer there: appending the event acquires history too.
    full: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

impl Modes {
    pub fn current(&self) -> Mode {
        if self.full.load(Ordering::Acquire) {
            Mode::Full
        } else {
            Mode::Inspect
        }
    }

    pub fn default_mode(&self) -> Mode {
        self.state.lock().unwrap().default
    }

    pub fn set_default(&self, mode: Mode) {
        self.state.lock().unwrap().default = mode;
    }

    pub fn set(&self, mode: Mode) -> Result<(), String> {
        let state = self.state.lock().unwrap();
        if self.current() == mode {
            return Ok(());
        }
        if let Some((archive, handle)) = &state.session {
            handle.append_event(archive, mode.event(None))?;
        }
        self.full.store(mode == Mode::Full, Ordering::Release);
        Ok(())
    }

    pub(crate) fn bind(&self, archive: Archive, handle: Option<Handle>) {
        let mut state = self.state.lock().unwrap();
        let mode = handle
            .as_ref()
            .map_or(state.default, |handle| handle.snapshot().current_mode());
        state.session = handle.map(|handle| (archive, handle));
        self.full.store(mode == Mode::Full, Ordering::Release);
    }
}
