//! The user selects the authority of future calls, shared by all agents.
use crate::json::Value;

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

    pub(crate) fn event(self, after_message: Option<usize>) -> Value {
        let mut fields = std::collections::BTreeMap::from([
            ("type".into(), Value::string("mode")),
            ("mode".into(), Value::string(self.id())),
        ]);
        if let Some(after_message) = after_message {
            fields.insert("after_message".into(), Value::number(after_message));
        }
        Value::Object(fields)
    }

    pub fn fact(self) -> &'static str {
        match self {
            Self::Inspect => "Read project files and consult the web",
            Self::Full => "Edit and run commands as your user",
        }
    }
}

/// The same allowlist drives the advertised catalog and dispatch, including
/// serial calls and parallel workers. New tools require an explicit choice.
impl Mode {
    pub fn offers(self, name: &str) -> bool {
        self == Self::Full
            || matches!(
                name,
                "read" | "list" | "search" | "web" | "process" | "agent" | "todo_list"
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
