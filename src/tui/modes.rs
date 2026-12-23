//! The user can change the conversation mode even while the worker holds the agent.
use super::{App, Feedback, Kind, selector::Selector};
use crate::mode::Mode;

impl App {
    pub(super) fn refresh_mode(&mut self) -> bool {
        let mode = self.modes.current();
        let changed = self.state.mode != mode;
        self.state.mode = mode;
        changed
    }

    pub(super) fn open_mode(&mut self, arguments: &str) {
        if arguments.is_empty() {
            self.state.selector = Some(Selector::mode(
                self.modes.current(),
                self.modes.default_mode(),
            ));
            return;
        }
        match Mode::parse(&arguments.to_ascii_lowercase()) {
            Some(mode) => self.apply_mode(mode),
            None => self.warn("Usage: /mode [inspect|full]"),
        }
    }

    pub(super) fn apply_mode(&mut self, mode: Mode) {
        let previous = self.modes.current();
        if mode == previous {
            return;
        }
        if let Err(error) = self.modes.set(mode) {
            self.state.notify(Feedback::result(
                Kind::Error,
                self.archive.redactor.text(&error),
            ));
            return;
        }
        self.refresh_mode();
        // Inspect only affects new calls. Persistent launches count here too,
        // even though they don't count towards confirmation on quit.
        let active = if mode == Mode::Inspect {
            self.sync_process_observer();
            self.process_observer.processes().map_or(0, |processes| {
                processes.iter().filter(|process| process.active()).count()
            })
        } else {
            0
        };
        let notice = match active {
            0 => {
                let fact = if self.held.is_some() {
                    "from the next call"
                } else {
                    "this conversation"
                };
                let message = format!("Mode: {} → {} · {fact}", previous.name(), mode.name());
                Feedback::result(Kind::Notice, message).change()
            }
            // Make the warning the first fact so it survives a narrow status row.
            1 => Feedback::result(Kind::Warning, "Inspect · 1 process keeps Full"),
            count => Feedback::result(
                Kind::Warning,
                format!("Inspect · {count} processes keep Full"),
            ),
        };
        self.state.notify(notice);
    }

    pub(super) fn save_default_mode(&mut self, mode: Mode) {
        let previous = self.config.settings.default_mode;
        if mode == previous {
            self.return_to_settings();
            return;
        }
        let mut settings = self.config.settings.clone();
        settings.default_mode = mode;
        let first_setup = !settings.has_model();
        let saved = if !first_setup {
            self.config.store.save(&settings)
        } else {
            Ok(())
        };
        if let Err(error) = saved {
            self.finish_setting(Kind::Error, &error, vec![]);
            return;
        }
        self.config.settings = settings;
        self.modes.set_default(mode);
        let current = self.modes.current();
        let fact = if first_setup {
            "this session · choose a default model to save".into()
        } else if current == mode {
            "new conversations".into()
        } else {
            format!("this conversation stays {}", current.name())
        };
        self.finish_setting_change(
            Kind::Notice,
            &format!(
                "Default mode: {} → {} · {fact}",
                previous.name(),
                mode.name()
            ),
            vec![],
        );
    }
}

#[cfg(test)]
mod tests;
