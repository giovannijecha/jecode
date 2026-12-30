//! `jecode skills`: scan the personal skill library without changing it.
//! A missing library is empty; nothing is created.

use super::{Context, Report};
use crate::cli::{Failure, Manage};
use crate::json::Value;
use crate::skills::Library;

pub fn run(context: &Context, command: &Manage) -> Result<Report, Failure> {
    let directory = context.home.join("skills");
    let mut library = Library::at(Some(directory.clone()));
    library.refresh();
    let report: Result<Report, Failure> = match command.action {
        "list" => {
            let skills = library.list();
            let warnings = library.warnings();
            let mut text = format!("{}\n", summary(skills.len(), warnings.len()));
            for skill in &skills {
                text.push_str(&format!("{}  {}\n", skill.name, skill.description));
            }
            for warning in warnings {
                text.push_str(&format!("Skipped  {warning}\n"));
            }
            text.push_str(&format!("Library: {}", directory.display()));
            Ok(Report::new(
                Value::object([
                    ("directory", Value::string(directory.to_string_lossy())),
                    (
                        "skills",
                        Value::Array(
                            skills
                                .iter()
                                .map(|skill| {
                                    Value::object([
                                        ("name", Value::string(&skill.name)),
                                        ("description", Value::string(&skill.description)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    (
                        "warnings",
                        Value::Array(warnings.iter().map(Value::string).collect()),
                    ),
                ]),
                text,
            ))
        }
        "show" => {
            let name = &command.operands[0];
            let (package, text) = library.source(name)?;
            Ok(Report::new(
                Value::object([
                    ("name", Value::string(name)),
                    ("path", Value::string(package.to_string_lossy())),
                    ("text", Value::string(&text)),
                ]),
                text,
            ))
        }
        action => unreachable!("skills {action}"),
    };
    Ok(report?.redact(&context.redactor()?))
}

fn summary(count: usize, skipped: usize) -> String {
    match (count, skipped) {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::test_support::Directory;
    use std::fs;

    #[test]
    fn summary_explains_empty_valid_and_skipped_entries() {
        assert_eq!(summary(0, 0), "No skills installed.");
        assert_eq!(summary(0, 1), "No valid skills found · 1 skipped");
        assert_eq!(summary(1, 1), "1 available skill · 1 skipped");
        assert_eq!(summary(2, 0), "2 available skills");
    }

    #[test]
    fn skill_listing_and_source_mask_saved_credentials_in_text_and_json() {
        let directory = Directory::new();
        let context = Context::at(directory.path());
        let key = "isolated-openrouter-secret-in-skill";
        context
            .store
            .save(&Settings::new(key.into(), "fixture/model".into()).unwrap())
            .unwrap();
        let package = directory.path().join("skills/check");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("SKILL.md"),
            format!("---\nname: check\ndescription: Verify {key}\n---\n\nUse {key} here.\n"),
        )
        .unwrap();
        for (action, operands) in [("list", &[][..]), ("show", &["check"][..])] {
            let command = Manage {
                family: "skills",
                action,
                operands: operands.iter().map(|value| (*value).into()).collect(),
                values: vec![],
            };
            let report = run(&context, &command).unwrap();
            assert!(!report.text.contains(key), "{}", report.text);
            assert!(
                !report.value.pretty().contains(key),
                "{}",
                report.value.pretty()
            );
            assert!(report.text.contains("[redacted]"));
        }
    }
}
