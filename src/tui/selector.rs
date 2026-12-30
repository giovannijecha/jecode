use super::editor::Editor;
use crate::{
    backend::Model,
    effort::Effort,
    session::commands::{COMMANDS, match_text},
};

mod providers;
pub(super) use providers::access;
mod sessions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Model(usize),
    Effort(Effort),
    Session(usize),
    Copy(usize),
    Provider(&'static str),
    Mode(crate::mode::Mode),
    /// A command by its place in the catalogue.
    Command(usize),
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
    Providers,
    Models,
    Efforts {
        model: Model,
    },
    Loading,
    Sessions {
        details: Vec<sessions::Detail>,
        launch: Option<crate::cli::Selection>,
        current: Option<usize>,
        delete: Option<usize>,
        working: bool,
    },
    Copy,
    /// This conversation's mode; `default` is for new conversations.
    Mode {
        default: crate::mode::Mode,
    },
    /// `Ctrl+G`: `later` marks the rows that wait for the running work.
    Commands {
        later: Vec<bool>,
    },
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
    /// A filtered model list hidden by its provider or effort picker.
    pub previous: Option<Box<Selector>>,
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

impl Selector {
    pub(in crate::tui) fn new(title: &str, purpose: Purpose, options: Vec<OptionRow>) -> Self {
        let searchable = !matches!(purpose, Purpose::Loading);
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
            previous: None,
        };
        selector.refresh();
        selector
    }
    /// A panel that waits for `message`, titled after what it will show.
    pub fn loading(title: &str, message: &str) -> Self {
        let mut menu = Self::new(title, Purpose::Loading, vec![]);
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
    pub fn models(models: &[Model], current: &str) -> Self {
        let options = models
            .iter()
            .enumerate()
            .map(|(index, model)| OptionRow {
                badge: (model.id == current).then_some(Badge::Current),
                search: model.name.clone(),
                ..row(model.id.clone(), "", Choice::Model(index))
            })
            .collect();
        let mut menu = Self::new("Model", Purpose::Models, options);
        menu.selected = models
            .iter()
            .position(|model| model.id == current)
            .unwrap_or(0);
        menu
    }
    pub fn efforts(model: Model, current: Effort) -> Self {
        let options = model
            .efforts
            .iter()
            .map(|effort| OptionRow {
                badge: (*effort == current).then_some(Badge::Current),
                ..row(effort.name(), "", Choice::Effort(*effort))
            })
            .collect();
        let context = model.id.clone();
        let mut menu = Self::new("Effort", Purpose::Efforts { model }, options);
        menu.context = context;
        menu.selected = menu
            .options
            .iter()
            .position(|option| matches!(option.choice, Choice::Effort(effort) if effort == current))
            .unwrap_or(0);
        menu
    }
    /// Whether typed text goes to this panel's input row.
    pub fn accepts_text(&self) -> bool {
        self.searchable
    }
    pub fn refresh(&mut self) {
        self.cancel_delete();
        if matches!(self.purpose, Purpose::Commands { .. }) {
            let query = format!("/{}", self.editor.text.trim_start_matches('/'));
            self.filtered = crate::session::commands::suggestions(&query)
                .into_iter()
                .map(|matched| Hit {
                    index: matched.index,
                    name: matched.positions,
                    fact: vec![],
                })
                .collect();
            self.selected = self.first_selectable();
            return;
        }
        let mut filtered: Vec<_> = self
            .options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                let name = match_text(&self.editor.text, &option.name);
                let fact = match_text(&self.editor.text, &option.fact);
                let search = match &self.purpose {
                    Purpose::Sessions { details, .. } => {
                        details[index].search(&self.editor.text, option)
                    }
                    _ => match_text(&self.editor.text, &option.search),
                };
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
        // An exact identity outranks mentions in another conversation.
        filtered.sort_by_key(|(score, hit)| {
            let name = &self.options[hit.index].name;
            let query = &self.editor.text;
            let exact = match &self.purpose {
                Purpose::Sessions { details, .. } => details[hit.index].exact(query, name),
                _ => false,
            };
            (!exact, *score, hit.index)
        });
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
            Purpose::Sessions { delete, .. } => *delete,
            _ => None,
        }
    }
    pub fn cancel_delete(&mut self) -> bool {
        match &mut self.purpose {
            Purpose::Sessions { delete, .. } => delete.take().is_some(),
            _ => false,
        }
    }
    pub fn toggle_delete(&mut self) {
        let index = self.filtered.get(self.selected).map(|hit| hit.index);
        if let Purpose::Sessions { delete, .. } = &mut self.purpose {
            *delete = if *delete == index { None } else { index };
        }
    }

    /// The rows carry no fact, so a filter matches names alone, as `/` does.
    pub fn commands(waits: impl Fn(&str) -> bool) -> Self {
        let options: Vec<OptionRow> = COMMANDS
            .iter()
            .enumerate()
            .map(|(index, command)| row(command.name, "", Choice::Command(index)))
            .collect();
        let later = vec![false; options.len()];
        let mut menu = Self::new("Commands", Purpose::Commands { later }, options);
        menu.hold_commands(waits);
        menu
    }

    /// Marks what must wait for the running work, moving the focus off it. Returns
    /// whether anything changed.
    pub fn hold_commands(&mut self, waits: impl Fn(&str) -> bool) -> bool {
        let Purpose::Commands { later } = &mut self.purpose else {
            return false;
        };
        let mut changed = false;
        for (held, row) in later.iter_mut().zip(&self.options) {
            let next = waits(&row.name);
            changed |= *held != next;
            *held = next;
        }
        if !changed {
            return false;
        }
        if !self.selectable(self.selected) {
            self.selected = self.first_selectable();
        }
        true
    }

    /// Whether the row at `position` of the filtered list can be chosen.
    pub fn selectable(&self, position: usize) -> bool {
        let Purpose::Commands { later } = &self.purpose else {
            return true;
        };
        self.filtered
            .get(position)
            .is_some_and(|hit| !later[hit.index])
    }

    fn first_selectable(&self) -> usize {
        (0..self.filtered.len())
            .find(|position| self.selectable(*position))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests;
