//! The user selects the authority of future calls, shared by all agents.
use crate::{export::Archive, json::Value, sessions::Handle};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Inspect,
    Full,
}

impl Mode {
    pub const ALL: [Self; 2] = [Self::Inspect, Self::Full];

    pub fn name(self) -> &'static str {
        match self {
            Self::Inspect => "Inspect",
            Self::Full => "Full",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Full => "full",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub(crate) fn event(self) -> Value {
        Value::object([
            ("type", Value::string("mode")),
            ("mode", Value::string(self.id())),
        ])
    }

    pub fn fact(self) -> &'static str {
        match self {
            Self::Inspect => "Read project files and consult the web",
            Self::Full => "Edit and run commands as your user",
        }
    }
}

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
            handle.append_event(archive, mode.event())?;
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

/// The same allowlist drives the advertised catalog and dispatch, including
/// individual steps and parallel workers. New tools require an explicit choice.
impl Mode {
    pub fn offers(self, name: &str) -> bool {
        self == Self::Full
            || matches!(
                name,
                "read"
                    | "list"
                    | "search"
                    | "web"
                    | "process"
                    | "agent"
                    | "steps"
                    | "goal"
                    | "todo_list"
                    | "ask_user"
            )
    }

    pub fn actions(self, name: &str) -> Option<&'static [&'static str]> {
        if self == Self::Full {
            return None;
        }
        match name {
            "process" => Some(&["list", "poll"]),
            "agent" => Some(&[
                "create", "update", "list", "inspect", "wait", "stop", "review", "diff", "close",
            ]),
            "web" => Some(&["fetch", "download", "crawl"]),
            _ => None,
        }
    }

    pub fn allows(self, name: &str, arguments: &Value) -> bool {
        if self == Self::Full {
            return true;
        }
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !self.offers(name)
            || self
                .actions(name)
                .is_some_and(|actions| !actions.contains(&action))
        {
            return false;
        }
        match name {
            "web" => {
                arguments.get("body").is_none()
                    && arguments
                        .get("method")
                        .is_none_or(|method| match method.as_str() {
                            Some("GET") => true,
                            Some("HEAD") => action != "crawl",
                            _ => false,
                        })
            }
            "agent" if action == "create" => arguments
                .get("tasks")
                .and_then(Value::as_array)
                .is_some_and(|tasks| {
                    tasks
                        .iter()
                        .all(|task| task.get("workspace").and_then(Value::as_str) == Some("shared"))
                }),
            _ => true,
        }
    }

    pub fn unavailable(target: &str) -> Value {
        Value::object([
            (
                "error",
                Value::string(format!(
                    "{target} is unavailable in Inspect. Only the user can choose /mode full; nothing ran."
                )),
            ),
            ("outcome", Value::string("unavailable")),
        ])
    }
}
