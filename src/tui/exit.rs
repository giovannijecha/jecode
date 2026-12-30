use super::{App, terminal::Key};
use crate::json::Value;
use std::io::{self, Write};

impl App {
    /// Ctrl+Q quits at once when idle; a running turn, background process or
    /// working collaborator asks first.
    pub(super) fn quit(&mut self) -> bool {
        let mut processes: Vec<_> = self
            .process_observer
            .processes()
            .unwrap_or_default()
            .into_iter()
            .filter(crate::tools::processes::Process::active)
            .map(|process| {
                let command = process.command.lines().next().unwrap_or_default();
                (
                    self.archive.redactor.text(command),
                    format!("background process {}", process.id),
                )
            })
            .collect();
        // Quitting stops a collaborator mid-assignment; it resumes as unknown.
        processes.extend(
            self.state
                .collaboration
                .iter()
                .filter(|record| super::agents::working(record))
                .map(|record| {
                    (
                        self.archive
                            .redactor
                            .text(super::agents::value(record, "title")),
                        format!(
                            "agent {} {}",
                            super::agents::number(record, "number"),
                            super::agents::status(record)
                        ),
                    )
                }),
        );
        if self.worker.is_none() && processes.is_empty() {
            return true;
        }
        self.state.quitting = Some(processes);
        false
    }

    /// Enter or a second Ctrl+Q stops the work and quits; Esc or Ctrl+C
    /// cancels. Other keys wait for the answer.
    pub(super) fn quit_key(&mut self, key: Key) -> bool {
        let plain = !key.ctrl() && !key.alt() && !key.shift();
        if plain && key.code == 13 || key.ctrl() && key.code == 81 {
            self.state.quitting = None;
            self.stop();
            return true;
        }
        if key.code == 27 || key.ctrl() && key.code == 67 {
            self.state.quitting = None;
        }
        false
    }

    // Called after the final checkpoint and input flush, outside the alternate screen.
    pub(super) fn print_exit(&self, error: Option<&str>) {
        match self.exit_line(error) {
            Ok(Some(command)) => {
                let _ = writeln!(io::stdout(), "{command}");
            }
            Err(message) => {
                let _ = writeln!(io::stderr(), "{message}");
            }
            Ok(None) => {}
        }
    }

    fn exit_line(&self, error: Option<&str>) -> Result<Option<String>, String> {
        if let Some(error) = error {
            let cause = self.archive.redactor.text(error);
            let cause = cause
                .trim_start_matches("Autosave failed: ")
                .trim_end_matches(". Session kept in memory.")
                .trim_end_matches('.');
            let cause = super::text::clean(cause);
            return Err(format!(
                "Autosave failed · Session not saved: {cause}. Check disk space and permissions in ~/.jecode/sessions."
            ));
        }
        Ok(self.resume_command())
    }

    fn resume_command(&self) -> Option<String> {
        let handle = self.persistence.as_ref()?;
        // A system prompt, local commands and attachment-only drafts don't count.
        let has_messages = self.archive.messages.lock().unwrap().iter().any(|message| {
            matches!(
                message.get("role").and_then(Value::as_str),
                Some("user" | "assistant")
            )
        });
        has_messages.then(|| handle.resume_command())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        test_support::Directory,
        tui::delete_tests::{app, seed},
    };

    #[test]
    fn exit_is_silent_until_a_message_and_prints_only_an_accepted_resume_command() {
        let home = Directory::new();
        let directory = Directory::new();
        let mut current = app(&home, &directory);
        current.state.editor.insert("unsent");
        current.persist_input(true);
        assert_eq!(current.exit_line(None).unwrap(), None);
        seed(&mut current, "saved");
        let handle = current.persistence.as_ref().unwrap();
        let token = handle.store().code_for(&handle.id());
        let message = current
            .exit_line(Some(
                "Autosave failed: access denied. Session kept in memory.",
            ))
            .unwrap_err();
        assert!(message.contains("access denied"));
        assert!(message.contains("Check disk space"));
        assert!(!message.contains("jecode resume"));
        assert!(!message.contains("kept in memory"));
        let command = current.exit_line(None).unwrap().unwrap();
        assert_eq!(command, format!("jecode resume {token}"));
        let arguments = command
            .split_whitespace()
            .skip(1)
            .map(std::ffi::OsString::from);
        assert!(matches!(
            crate::cli::parse(arguments).map(|invocation| invocation.action),
            Ok(crate::cli::Action::Run(crate::cli::Run {
                start: crate::cli::Start::Resume(crate::cli::Resume::Id(id)),
                ..
            })) if id == token
        ));
    }
}
