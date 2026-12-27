//! `jecode skills`: scan the personal skill library without changing it.
//! A missing library is empty; nothing is created.

use super::{Context, Report};
use crate::cli::{Failure, Manage};
use crate::json::Value;
use crate::skills::Library;

#[cfg(test)]
mod tests;

pub fn run(context: &Context, command: &Manage) -> Result<Report, Failure> {
    let directory = context.home.join("skills");
    let mut library = Library::at(Some(directory.clone()));
    library.refresh();
    let report: Result<Report, Failure> = match command.action {
        "list" => {
            let skills = library.list();
            let (summary, details) = skills_catalog(
                skills
                    .iter()
                    .map(|skill| (skill.name.clone(), skill.description.clone())),
                library.warnings(),
            );
            let mut text = format!("{summary}\n");
            for (name, description) in &details {
                text.push_str(&format!("{name}  {description}\n"));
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
                        Value::Array(library.warnings().iter().map(Value::string).collect()),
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

fn skills_catalog(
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

#[cfg(test)]
mod catalog_tests {
    use super::skills_catalog;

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
