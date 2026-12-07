use super::*;
use crate::session::lines::Blocking;
use std::io::Cursor;

#[test]
fn comparison_has_no_default_and_only_a_submitted_choice_can_replace() {
    let current = Goal {
        objective: "Verify fixture-secret".into(),
        status: Status::Completed,
        detail: None,
        revision: 1,
        turns: 2,
        started: 0,
        updated: 0,
    };
    for (input, decision) in [
        ("1\n", Decision::Replace),
        ("\n1\n", Decision::Replace),
        ("2\n", Decision::Keep),
        ("/cancel\n", Decision::Close),
        ("\n", Decision::Close),
        ("", Decision::Close),
        ("1", Decision::Close),
    ] {
        let mut output = Vec::new();
        let redactor = Redactor::new("fixture-secret".into());
        assert_eq!(
            confirm(
                &current,
                "Verify the new export",
                Some(Some("Reason with \x1b control")),
                &redactor,
                &mut Blocking(&mut Cursor::new(input)),
                &mut output
            )
            .unwrap(),
            decision,
        );
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Replace Goal · from the model"));
        assert!(output.contains("Current:\n    Verify [redacted]"));
        assert!(output.contains("Proposed:\n    Verify the new export"));
        assert!(output.contains("Save it as paused; /goal resume starts it"));
        assert!(!output.contains('\x1b'));
    }
}

#[test]
fn goal_has_one_conversation_entry_for_completion_and_both_help_surfaces() {
    use crate::session::commands::{COMMANDS, help};
    let entries = COMMANDS
        .iter()
        .filter(|command| command.name == "/goal")
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].group(), "Conversation");
    for tui in [false, true] {
        assert_eq!(
            help(tui)
                .lines()
                .filter(|line| line.starts_with("/goal "))
                .count(),
            1
        );
    }
}
