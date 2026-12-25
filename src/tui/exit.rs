use super::App;
use crate::json::Value;
use std::io::{self, Write};

impl App {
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
        has_messages.then(|| format!("jecode resume {}", handle.store().code_for(&handle.id())))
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
                plain: false,
                ..
            })) if id == token
        ));
    }
}
