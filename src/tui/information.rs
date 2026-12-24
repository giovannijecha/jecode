use crate::session::commands::COMMANDS;

/// A read-only panel of labeled rows, in one or more sections. A row with an
/// empty value starts a group.
pub(super) struct Information {
    pub title: String,
    pub context: String,
    pub sections: Vec<Section>,
    pub section: usize,
    pub offset: usize,
}

pub(super) struct Section {
    pub name: String,
    pub aside: String,
    pub details: Vec<(String, String)>,
    /// Labels are key names, drawn as keycaps.
    pub keys: bool,
}

/// Keyboard controls by group, for `/help`. Several keys join with ` · `.
const KEYS: &[(&str, &[(&str, &str)])] = &[
    (
        "Composer",
        &[
            (
                "Enter",
                "Send · while working, joins the turn before its next model request",
            ),
            ("Ctrl+J", "New line · Shift/Alt+Enter when supported"),
            (
                "Ctrl+G",
                "Commands · run one and keep writing, the draft stays as it is",
            ),
            ("$", "Skills · choose a personal skill and insert $name"),
            ("@", "Files · choose a workspace file and insert @path"),
            ("Tab", "Replace the $ or @ reference at the caret"),
            ("Ctrl+P/N", "Sent prompt history · commands are excluded"),
            ("↑", "Edit the pending draft from an empty composer"),
        ],
    ),
    (
        "Conversation",
        &[
            (
                "PgUp/PgDn",
                "Scroll, also with the mouse wheel · new output keeps your reading position",
            ),
            ("Alt+Home/End", "Conversation start / follow latest output"),
            ("Ctrl+O", "Expand/collapse the last finished turn's tools"),
            (
                "Esc · Ctrl+C",
                "Close panel / prompt history · stop work · Ctrl+C also clears the draft",
            ),
            ("Ctrl+Q", "Quit, asking first while work runs"),
        ],
    ),
    (
        "In panels",
        &[
            (
                "Ctrl+D",
                "/resume: mark deletion · /process: mark a process to stop · API keys: mark removal · Enter confirms, Esc cancels",
            ),
            (
                "b",
                "/process: move a command a call is waiting for into the background",
            ),
            ("m", "/process: mute or unmute alerts for a live monitor"),
            (
                "Tab",
                "/process output: switch Output and Errors · End follows",
            ),
        ],
    ),
];

/// The `/help` rows as recorded: every command, then the keyboard controls.
pub(super) fn help_details() -> Vec<(String, String)> {
    let mut details: Vec<(String, String)> = COMMANDS
        .iter()
        .map(|command| (command.name.into(), command.description(true).into()))
        .collect();
    details.extend(
        KEYS.iter()
            .flat_map(|(_, rows)| rows.iter())
            .map(|(key, text)| ((*key).into(), (*text).into())),
    );
    details
}

impl Information {
    pub fn new(title: String, details: Vec<(String, String)>) -> Self {
        Self {
            title,
            context: String::new(),
            sections: vec![Section {
                name: String::new(),
                aside: String::new(),
                details,
                keys: false,
            }],
            section: 0,
            offset: 0,
        }
    }

    /// `/help`: commands and keys as sections.
    pub fn help() -> Self {
        let commands: Vec<_> = COMMANDS
            .iter()
            .map(|command| (command.tui_usage.into(), command.description(true).into()))
            .collect();
        let mut keys = Vec::new();
        for (group, rows) in KEYS {
            keys.push(((*group).into(), String::new()));
            keys.extend(
                rows.iter()
                    .map(|(key, text)| ((*key).into(), (*text).into())),
            );
        }
        let count = keys.iter().filter(|(_, text)| !text.is_empty()).count();
        // Shell commands manage what lives outside a conversation, such as
        // updates and saved conversations; they run in another terminal.
        let shell = crate::cli::help::command_summaries();
        Self {
            title: "Help".into(),
            context: String::new(),
            sections: vec![
                Section {
                    name: "Commands".into(),
                    aside: format!("{} commands", commands.len()),
                    details: commands,
                    keys: false,
                },
                Section {
                    name: "Keys".into(),
                    aside: format!("{count} keys"),
                    details: keys,
                    keys: true,
                },
                Section {
                    name: "Shell".into(),
                    aside: "run in a terminal · jecode --help".into(),
                    details: shell,
                    keys: false,
                },
            ],
            section: 0,
            offset: 0,
        }
    }

    pub fn context(mut self, context: &str) -> Self {
        context.clone_into(&mut self.context);
        self
    }

    pub fn aside(mut self, aside: &str) -> Self {
        aside.clone_into(&mut self.sections[0].aside);
        self
    }

    pub fn current(&self) -> &Section {
        &self.sections[self.section.min(self.sections.len() - 1)]
    }
}

#[cfg(test)]
mod tests {
    use super::Information;

    #[test]
    fn help_lists_shell_commands_from_the_command_line_table() {
        let help = Information::help();
        let shell = &help.sections[2];
        assert_eq!(shell.name, "Shell");
        for command in [
            "jecode update",
            "jecode doctor",
            "jecode sessions",
            "jecode skills",
        ] {
            assert!(
                shell.details.iter().any(|(name, _)| name == command),
                "missing {command}"
            );
        }
        assert!(!shell.details.iter().any(|(name, _)| name == "jecode help"));
    }

    #[test]
    fn help_keys_explain_composer_references() {
        let help = Information::help();
        let keys = &help.sections[1].details;
        for (key, detail) in [
            ("$", "personal skill"),
            ("@", "workspace file"),
            ("Tab", "reference at the caret"),
        ] {
            assert!(
                keys.iter()
                    .any(|(shown, explanation)| shown == key && explanation.contains(detail)),
                "missing {key} reference help"
            );
        }
    }
}
