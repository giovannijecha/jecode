pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
}

pub const COMMANDS: [Command; 8] = [
    Command {
        name: "/new",
        description: "Start a new conversation",
    },
    Command {
        name: "/resume",
        description: "Resume or delete a conversation in this folder",
    },
    Command {
        name: "/model",
        description: "Choose the model for this conversation",
    },
    Command {
        name: "/effort",
        description: "Choose the reasoning effort for this conversation",
    },
    Command {
        name: "/mode",
        description: "Choose Inspect or Full for this conversation",
    },
    Command {
        name: "/export",
        description: "Save the current conversation as JSON",
    },
    Command {
        name: "/copy",
        description: "Copy the last completed response or one of its blocks",
    },
    Command {
        name: "/exit",
        description: "Quit after pending work completes",
    },
];

/// Multiline text and attachments are ordinary input, even with a leading slash.
pub fn from_prompt(prompt: &crate::attachments::Prompt) -> Option<(&str, &str)> {
    if prompt.attachments.is_empty() {
        split(&prompt.text)
    } else {
        None
    }
}

pub fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    if !text.starts_with('/') || text.contains('\n') {
        return None;
    }
    let (name, arguments) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    Some((name, arguments.trim()))
}

pub fn canonical(name: &str) -> &str {
    if name.eq_ignore_ascii_case("/quit") {
        "/exit"
    } else if name.eq_ignore_ascii_case("/clear") {
        "/new"
    } else {
        name
    }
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
    fn visible_commands_exclude_hidden_aliases_and_retired_commands() {
        assert_eq!(suggestions("/").len(), 8);
        for name in ["/skills", "/help", "/process", "/settings", "/setup"] {
            assert!(suggestions(name).is_empty());
        }
        for hidden in [
            "/tmp",
            "/ask",
            "/init",
            "/quit",
            "/clear",
            "/setup",
            "/settings",
            "/goal",
            "/routing",
            "/agents",
            "/todo",
            "/process",
        ] {
            assert!(!COMMANDS.iter().any(|command| command.name == hidden));
        }
        assert_eq!(canonical("/QUIT"), "/exit");
        assert_eq!(canonical("/CLEAR"), "/new");
        assert_eq!(split("  /MoDe \t "), Some(("/MoDe", "")));
    }
}
