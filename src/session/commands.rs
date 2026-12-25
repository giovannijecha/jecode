pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
    pub usage: &'static str,
}

impl Command {
    pub fn description(&self, tui: bool) -> &'static str {
        match (tui, self.name) {
            (false, "/process") => "List processes, inspect output or send local input",
            (false, "/help") => "Show commands",
            (false, "/exit") => "Quit",
            _ => self.description,
        }
    }
}

pub const COMMANDS: [Command; 12] = [
    Command {
        name: "/new",
        description: "Start a new conversation",
        usage: "/new",
    },
    Command {
        name: "/resume",
        description: "Resume or delete a conversation in this folder",
        usage: "/resume [CODE|ID]",
    },
    Command {
        name: "/model",
        description: "Choose the model for this conversation",
        usage: "/model [ID]",
    },
    Command {
        name: "/effort",
        description: "Choose the reasoning effort for this conversation",
        usage: "/effort [NAME]",
    },
    Command {
        name: "/mode",
        description: "Choose Inspect or Full for this conversation",
        usage: "/mode [inspect|full]",
    },
    Command {
        name: "/settings",
        description: "Change saved defaults and account credentials",
        usage: "/settings",
    },
    Command {
        name: "/export",
        description: "Save the current conversation as JSON",
        usage: "/export",
    },
    Command {
        name: "/copy",
        description: "Copy the last completed response or one of its blocks",
        usage: "/copy",
    },
    Command {
        name: "/process",
        description: "Inspect output or stop a running process",
        usage: "/process [ID]",
    },
    Command {
        name: "/agents",
        description: "Inspect collaborators in this conversation",
        usage: "/agents",
    },
    Command {
        name: "/todo",
        description: "Inspect this conversation's current plan",
        usage: "/todo",
    },
    Command {
        name: "/exit",
        description: "Quit after pending work completes",
        usage: "/exit",
    },
];

const PLAIN_ONLY: [Command; 3] = [
    Command {
        name: "/help",
        description: "Show commands and keyboard controls",
        usage: "/help",
    },
    Command {
        name: "/skills",
        description: "List available personal skills",
        usage: "/skills",
    },
    Command {
        name: "/tmp",
        description: "Show session temporary files; /tmp clean clears them",
        usage: "/tmp [clean]",
    },
];

pub fn plain() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().chain(&PLAIN_ONLY)
}

const PLAIN_CONTROLS: &str = "/process write ID TEXT    Send one line directly to an interactive process\n/process interrupt ID     Send Ctrl+C to an interactive process\n/process resize ID C R    Resize its terminal to C columns and R rows\n/process stop ID          Request a stop for a running process\n\nDo not enter passwords here. Plain input is visible.\nType a message and press Enter to send it. Type /exit to quit.\nIn /resume, type d NUMBER or d ID to delete a listed conversation.";

pub fn help() -> String {
    let mut rows = plain()
        .map(|command| format!("{:<16} {}", command.usage, command.description(false)))
        .collect::<Vec<_>>();
    rows.push(String::new());
    rows.push(PLAIN_CONTROLS.into());
    rows.join("\n")
}

pub fn skills_catalog(
    skills: impl IntoIterator<Item = (String, String)>,
    warnings: &[String],
) -> (String, Vec<(String, String)>) {
    let mut details: Vec<_> = skills.into_iter().collect();
    let count = details.len();
    let result = match (count, warnings.len()) {
        (0, 0) => "No skills installed.".to_owned(),
        (0, skipped) => format!("No valid skills found · {skipped} skipped"),
        (count, 0) => format!(
            "{count} available {}",
            if count == 1 { "skill" } else { "skills" }
        ),
        (count, skipped) => format!(
            "{count} available {} · {skipped} skipped",
            if count == 1 { "skill" } else { "skills" }
        ),
    };
    details.extend(
        warnings
            .iter()
            .cloned()
            .map(|warning| ("Skipped".into(), warning)),
    );
    (result, details)
}

pub fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let (name, arguments) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    name.starts_with('/').then_some((name, arguments.trim()))
}

pub fn canonical(name: &str) -> &str {
    if name.eq_ignore_ascii_case("/quit") {
        "/exit"
    } else if name.eq_ignore_ascii_case("/clear") {
        "/new"
    } else if name.eq_ignore_ascii_case("/setup") {
        "/settings"
    } else {
        name
    }
}

/// Returns the ID after a local `/process stop ID` action, including an empty
/// ID when `stop` was supplied without an argument.
pub fn process_stop_id(arguments: &str) -> Option<&str> {
    let mut parts = arguments.trim().splitn(2, char::is_whitespace);
    parts
        .next()
        .filter(|action| action.eq_ignore_ascii_case("stop"))
        .map(|_| parts.next().unwrap_or("").trim())
}

#[derive(Clone, Debug)]
pub struct Match {
    pub index: usize,
    pub positions: Vec<usize>,
    score: usize,
}
pub fn match_text(query: &str, candidate: &str) -> Option<(usize, Vec<usize>)> {
    let query: Vec<char> = query.to_lowercase().chars().collect();
    let candidate: Vec<char> = candidate.to_lowercase().chars().collect();
    if query.is_empty() {
        return Some((0, vec![]));
    }
    if let Some(start) = candidate
        .windows(query.len())
        .position(|window| window == query)
    {
        return Some((start, (start..start + query.len()).collect()));
    }
    let mut positions = Vec::new();
    let mut cursor = 0;
    for character in query {
        let offset = candidate[cursor..]
            .iter()
            .position(|value| *value == character)?;
        cursor += offset;
        positions.push(cursor);
        cursor += 1;
    }
    let score =
        1000 + positions.last().copied().unwrap_or(0) - positions.first().copied().unwrap_or(0);
    Some((score, positions))
}
pub fn suggestions(query: &str) -> Vec<Match> {
    let mut matches: Vec<_> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(index, command)| {
            match_text(query, command.name).map(|(score, positions)| Match {
                index,
                score,
                positions,
            })
        })
        .collect();
    // An exact /mode must come before its longer prefix match /model.
    matches.sort_by_key(|matched| {
        (
            matched.score,
            !COMMANDS[matched.index].name.eq_ignore_ascii_case(query),
            matched.index,
        )
    });
    matches
}

pub fn unknown(name: &str) -> String {
    let correction = COMMANDS
        .iter()
        .map(|command| (distance(name, command.name), command.name))
        .min();
    match correction {
        Some((distance, correction)) if distance <= 2 => {
            format!("Unknown command: {name}. Did you mean {correction}?")
        }
        _ => format!("Unknown command: {name}. Use Ctrl+G to see commands."),
    }
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.to_lowercase().chars().collect();
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, a) in a.to_lowercase().chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, b) in b.iter().enumerate() {
            let old = row[j + 1];
            row[j + 1] = (previous + usize::from(a != *b))
                .min(row[j] + 1)
                .min(old + 1);
            previous = old;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contiguous_matches_rank_first_and_typos_get_a_local_correction() {
        let matches = suggestions("/MO");
        assert_eq!(COMMANDS[matches[0].index].name, "/model");
        assert_eq!(matches[0].positions, [0, 1, 2]);
        assert_eq!(COMMANDS[suggestions("/mdl")[0].index].name, "/model");
        assert!(suggestions("/nonsense").is_empty());
        assert_eq!(COMMANDS[suggestions("/mode")[0].index].name, "/mode");
        assert!(unknown("/modle").ends_with("/mode?"));
        assert!(unknown("/modell").ends_with("/model?"));
    }

    #[test]
    fn process_stop_parser_preserves_the_remaining_id() {
        assert_eq!(process_stop_id("stop process-1"), Some("process-1"));
        assert_eq!(process_stop_id(" STOP \t process-1  "), Some("process-1"));
        assert_eq!(process_stop_id("stop"), Some(""));
        assert_eq!(process_stop_id("stop  "), Some(""));
        assert_eq!(process_stop_id("stopping process-1"), None);
        assert_eq!(process_stop_id("process-1"), None);
    }

    #[test]
    fn visible_commands_share_catalog_and_help_without_hidden_aliases() {
        assert_eq!(suggestions("/").len(), 12);
        for command in plain() {
            assert!(help().contains(command.usage));
        }
        for name in ["/skills", "/help", "/tmp"] {
            assert!(help().contains(name));
            assert!(suggestions(name).is_empty());
        }
        for hidden in [
            "/ask", "/init", "/quit", "/clear", "/setup", "/goal", "/routing",
        ] {
            assert!(!COMMANDS.iter().any(|command| command.name == hidden));
            assert!(!help().contains(hidden));
        }
        assert_eq!(canonical("/QUIT"), "/exit");
        assert_eq!(canonical("/CLEAR"), "/new");
        assert_eq!(canonical("/SETUP"), "/settings");
        assert_eq!(split("  /MoDe \t "), Some(("/MoDe", "")));
        assert!(!help().contains("Alt+V"));
        assert_eq!(help().matches("/todo ").count(), 1);
    }

    #[test]
    fn skills_catalog_explains_empty_valid_and_skipped_entries() {
        assert_eq!(
            skills_catalog([], &[]),
            ("No skills installed.".into(), vec![])
        );
        assert_eq!(
            skills_catalog([], &["invalid metadata".into()]),
            (
                "No valid skills found · 1 skipped".into(),
                vec![("Skipped".into(), "invalid metadata".into())]
            )
        );
        assert_eq!(
            skills_catalog(
                [("review".into(), "Inspect a change".into())],
                &["broken skill".into()]
            ),
            (
                "1 available skill · 1 skipped".into(),
                vec![
                    ("review".into(), "Inspect a change".into()),
                    ("Skipped".into(), "broken skill".into())
                ]
            )
        );
    }
}
