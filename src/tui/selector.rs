use super::editor::Editor;
use crate::{
    backend::{Entry, Model, Routing},
    effort::Effort,
    session::commands::match_text,
};

mod commands;
mod lsp;
mod mcp;
mod permissions;
mod providers;
mod references;
mod settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Model,
    Effort,
    Routing,
    Permissions,
    /// Opens Auto-compact and Prompt cache, which live under it.
    Context,
    AutoCompact,
    PromptCache,
    Theme,
    Providers,
    Mcp,
    Lsp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderGroup {
    ApiKeys,
    Credentials,
}
#[derive(Clone, Copy)]
pub enum Choice {
    Model(usize),
    Effort(Effort),
    Routing(usize),
    Setting(Setting),
    Session(usize),
    Copy(usize),
    Provider(&'static str),
    ProviderGroup(ProviderGroup),
    Credentials,
    ApiKeys,
    Account(usize),
    AddAccount,
    SignOut,
    ManageUsage,
    ApiKey(&'static str),
    Level(crate::permissions::Level),
    Retention(crate::backend::CacheRetention),
    Theme(crate::config::Theme),
    /// A command by its place in the catalogue.
    Command(usize),
    Remembered,
    Grant(usize),
    Mcp(usize, Option<super::mcp::Health>),
    Lsp(usize),
    /// A skill or file row by its place in the selector's rows.
    Reference(usize),
}
/// The right-aligned status of an option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Badge {
    Current,
    Default,
    Note(String),
}
pub struct OptionRow {
    pub name: String,
    /// One short fact beside the name, such as a model's friendly name.
    pub fact: String,
    /// Searchable detail that does not need space in the row.
    pub search: String,
    pub badge: Option<Badge>,
    pub choice: Choice,
}
pub struct Hit {
    pub index: usize,
    pub name: Vec<usize>,
    pub fact: Vec<usize>,
}

pub enum Purpose {
    ProviderGroups {
        defaults: bool,
    },
    Providers {
        defaults: bool,
        group: ProviderGroup,
    },
    ProviderSettings,
    Credentials,
    /// `delete` marks a saved key for removal until Enter confirms it.
    ApiKeys {
        delete: Option<usize>,
    },
    Accounts,
    Account {
        confirm_sign_out: bool,
    },
    Models {
        defaults: bool,
    },
    Efforts {
        model: Model,
        defaults: bool,
    },
    Settings,
    /// Settings › Context: the saved context and cache preferences.
    Context,
    /// Routing for the conversation, or the saved default for `model`.
    Routing {
        defaults: bool,
        model: String,
        entries: Vec<Entry>,
        /// Muted rows after the focused choice's help.
        notes: Vec<String>,
    },
    Key(&'static str),
    /// Percentage input for the automatic compaction threshold.
    AutoCompact,
    /// How long Claude prompt caches last.
    PromptCache,
    /// Which inks the interface draws with.
    Theme,
    Loading,
    Sessions {
        launch: Option<crate::cli::Selection>,
        current: Option<usize>,
        delete: Option<usize>,
        working: bool,
        /// Session ID and redacted reason for the last failed deletion in this picker.
        failure: Option<(String, String)>,
    },
    Copy,
    /// This conversation's level; `default` is for new conversations.
    Permissions {
        default: crate::permissions::Level,
    },
    DefaultPermissions,
    /// Grants extend Workspace only; `paused` names another level.
    Remembered {
        grants: Vec<crate::permissions::Grant>,
        display: Vec<crate::permissions::Grant>,
        paused: Option<crate::permissions::Level>,
    },
    Mcp(super::mcp::Panel),
    Lsp(super::lsp::Panel),
    /// `Ctrl+G`: `later` marks the rows that wait for the running work.
    Commands {
        later: Vec<bool>,
    },
    /// `$`: personal skills, written as `$name` at `origin`; `notes` explain skipped ones.
    Skills {
        origin: super::references::Origin,
        notes: Vec<String>,
    },
    /// `@`: workspace files, written as `@path` at the browser's origin.
    Files(Box<super::references::Browser>),
}

pub struct Selector {
    pub title: String,
    /// Muted context after the title, such as the model a choice applies to.
    pub context: String,
    /// The menu this one returns to with Esc, shown as a breadcrumb.
    pub parent: Option<&'static str>,
    /// What a waiting panel is doing.
    pub message: String,
    pub purpose: Purpose,
    pub options: Vec<OptionRow>,
    pub filtered: Vec<Hit>,
    pub selected: usize,
    pub editor: Editor,
    pub searchable: bool,
}

fn row(name: impl Into<String>, fact: impl Into<String>, choice: Choice) -> OptionRow {
    OptionRow {
        name: name.into(),
        fact: fact.into(),
        search: String::new(),
        badge: None,
        choice,
    }
}

/// A listing name that only restates the id, `Anthropic: Claude Opus 5.5`
/// beside `anthropic/claude-opus-5.5`, adds nothing to its row.
fn restates(id: &str, name: &str) -> bool {
    let key = |value: &str| {
        value
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|ch| ch.to_ascii_lowercase())
            .collect::<String>()
    };
    let tail = key(id.rsplit('/').next().unwrap_or(id));
    let short = name.split_once(": ").map_or(name, |(_, rest)| rest);
    [name, short].into_iter().any(|name| key(name) == tail)
}

const SETTINGS: &str = "Settings";
const CONTEXT: &str = "Context";

impl Selector {
    pub(in crate::tui) fn new(title: &str, purpose: Purpose, options: Vec<OptionRow>) -> Self {
        // Digits 1–9 pick up to nine options; above that, typing filters.
        let searchable = options.len() > 9;
        let mut selector = Self {
            title: title.into(),
            context: String::new(),
            parent: None,
            message: String::new(),
            purpose,
            options,
            filtered: vec![],
            selected: 0,
            editor: Editor::default(),
            searchable,
        };
        selector.refresh();
        selector
    }
    fn under_settings(mut self, defaults: bool) -> Self {
        self.parent = defaults.then_some(SETTINGS);
        self
    }
    fn under_context(mut self) -> Self {
        self.parent = Some(CONTEXT);
        self
    }
    /// A panel that waits for `message`, titled after what it will show.
    pub fn loading(title: &str, message: &str, settings: bool) -> Self {
        let mut menu = Self::new(title, Purpose::Loading, vec![]).under_settings(settings);
        message.clone_into(&mut menu.message);
        menu
    }
    pub fn copy(targets: &[crate::copy::Target]) -> Self {
        let options = targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                let preview = crate::copy::preview(&target.text);
                OptionRow {
                    search: preview,
                    ..row(super::text::clip(&target.name, 64), "", Choice::Copy(index))
                }
            })
            .collect();
        Self::new("Copy to clipboard", Purpose::Copy, options)
    }
    pub fn sessions(sessions: &[crate::sessions::Summary], current: &str) -> Self {
        let options = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| OptionRow {
                badge: Some(if session.id == current {
                    Badge::Current
                } else {
                    Badge::Note(session.elapsed())
                }),
                search: session.description(),
                ..row(session.title.clone(), "", Choice::Session(index))
            })
            .collect();
        let mut menu = Self::new(
            "Resume",
            Purpose::Sessions {
                launch: None,
                current: sessions.iter().position(|session| session.id == current),
                delete: None,
                working: false,
                failure: None,
            },
            options,
        );
        "current folder".clone_into(&mut menu.context);
        menu.selected = sessions
            .iter()
            .position(|session| session.id != current)
            .unwrap_or(0);
        menu
    }
    pub fn models(models: &[Model], defaults: bool, current: &str) -> Self {
        let options = models
            .iter()
            .enumerate()
            .map(|(index, model)| OptionRow {
                badge: (model.id == current).then_some(Badge::Current),
                search: model.name.clone(),
                ..row(
                    model.id.clone(),
                    if restates(&model.id, &model.name) {
                        String::new()
                    } else {
                        model.name.clone()
                    },
                    Choice::Model(index),
                )
            })
            .collect();
        let mut menu = Self::new(
            if defaults { "Default model" } else { "Model" },
            Purpose::Models { defaults },
            options,
        )
        .under_settings(defaults);
        if !defaults {
            "this conversation".clone_into(&mut menu.context);
        }
        menu
    }
    pub fn efforts(model: Model, defaults: bool, current: Effort) -> Self {
        let options = model
            .efforts
            .iter()
            .map(|effort| OptionRow {
                badge: (*effort == current).then_some(Badge::Current),
                ..row(effort.name(), "", Choice::Effort(*effort))
            })
            .collect();
        let context = model.id.clone();
        let mut menu = Self::new(
            if defaults { "Default effort" } else { "Effort" },
            Purpose::Efforts { model, defaults },
            options,
        )
        .under_settings(defaults);
        menu.context = context;
        menu.selected = menu
            .options
            .iter()
            .position(|option| matches!(option.choice, Choice::Effort(effort) if effort == current))
            .unwrap_or(0);
        menu
    }
    /// Focus starts on `current`, which the entries mark.
    pub fn routing(
        model: &str,
        defaults: bool,
        entries: Vec<Entry>,
        current: &Routing,
        notes: Vec<String>,
    ) -> Self {
        let options = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| OptionRow {
                badge: (entry.routing == *current).then_some(Badge::Current),
                search: entry.description.clone(),
                ..row(
                    entry.name.clone(),
                    entry.facts.clone(),
                    Choice::Routing(index),
                )
            })
            .collect();
        let focus = entries
            .iter()
            .position(|entry| entry.routing == *current)
            .unwrap_or(0);
        let purpose = Purpose::Routing {
            defaults,
            model: model.into(),
            entries,
            notes,
        };
        let mut menu = Self::new(
            if defaults {
                "Default routing"
            } else {
                "Routing"
            },
            purpose,
            options,
        )
        .under_settings(defaults);
        model.clone_into(&mut menu.context);
        menu.selected = focus;
        menu
    }
    pub fn key(backend: &'static str) -> Self {
        let title = crate::backend::info(backend)
            .map_or_else(|| format!("{backend} API key"), |info| info.key_label());
        let mut menu = Self::new(&title, Purpose::Key(backend), vec![]);
        menu.parent = Some("Providers");
        menu
    }
    pub fn auto_compact(current: u8) -> Self {
        let mut menu = Self::new("Auto-compact at", Purpose::AutoCompact, vec![]).under_context();
        menu.editor.set(current.to_string().into());
        menu
    }
    /// Whether typed text goes to this panel's input row.
    pub fn accepts_text(&self) -> bool {
        self.searchable
            || matches!(
                self.purpose,
                Purpose::Key(_)
                    | Purpose::AutoCompact
                    | Purpose::Mcp(super::mcp::Panel::Field(_))
                    | Purpose::Lsp(super::lsp::Panel::Field(_))
            )
    }
    pub fn refresh(&mut self) {
        self.cancel_delete();
        if matches!(self.purpose, Purpose::Files(_)) {
            self.refresh_files(false);
            return;
        }
        let mut filtered: Vec<_> = self
            .options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                let name = match_text(&self.editor.text, &option.name);
                let fact = match_text(&self.editor.text, &option.fact);
                let search = match_text(&self.editor.text, &option.search);
                let fact = match (fact, search) {
                    (Some(fact), Some(search)) if fact.0 <= search.0 => Some(fact),
                    (_, Some((score, _))) => Some((score, vec![])),
                    (fact, None) => fact,
                };
                match (name, fact) {
                    (Some((score, positions)), other)
                        if other.as_ref().is_none_or(|(other, _)| score <= *other) =>
                    {
                        Some((
                            score,
                            Hit {
                                index,
                                name: positions,
                                fact: vec![],
                            },
                        ))
                    }
                    (_, Some((score, positions))) => Some((
                        score,
                        Hit {
                            index,
                            name: vec![],
                            fact: positions,
                        },
                    )),
                    _ => None,
                }
            })
            .collect();
        filtered.sort_by_key(|(score, hit)| (*score, hit.index));
        self.filtered = filtered.into_iter().map(|(_, hit)| hit).collect();
        self.selected = self.first_selectable();
    }
    pub fn move_selection(&mut self, up: bool) {
        self.cancel_delete();
        // A row that cannot be chosen is stepped over; at the end the focus stays.
        let mut next = self.selected;
        while let Some(after) = if up {
            next.checked_sub(1)
        } else {
            (next + 1 < self.filtered.len()).then_some(next + 1)
        } {
            next = after;
            if self.selectable(next) {
                self.selected = next;
                return;
            }
        }
    }
    pub fn chosen(&self) -> Option<Choice> {
        self.filtered
            .get(self.selected)
            .filter(|_| self.selectable(self.selected))
            .map(|hit| self.options[hit.index].choice)
    }
    pub fn delete_target(&self) -> Option<usize> {
        match &self.purpose {
            Purpose::Sessions { delete, .. } | Purpose::ApiKeys { delete } => *delete,
            _ => None,
        }
    }
    pub fn cancel_delete(&mut self) -> bool {
        match &mut self.purpose {
            Purpose::Sessions { delete, .. } | Purpose::ApiKeys { delete } => {
                delete.take().is_some()
            }
            _ => false,
        }
    }
    pub fn toggle_delete(&mut self) {
        let index = self.filtered.get(self.selected).map(|hit| hit.index);
        match &mut self.purpose {
            Purpose::Sessions { delete, .. } => {
                *delete = if *delete == index { None } else { index };
            }
            // Only a saved key, which its row's badge shows, can be removed.
            Purpose::ApiKeys { delete } => {
                let saved = index.filter(|index| self.options[*index].badge.is_some());
                *delete = if *delete == saved { None } else { saved };
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
