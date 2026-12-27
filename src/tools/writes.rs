//! Write and edit calls. An edit names one file with `path`, or several with
//! `files`: one call instead of a model round trip per file. Each file of a
//! multi-file edit takes the single-file route and applies all or nothing; a
//! failed file never stops the others, and its entry says why.

use super::{Tools, edit, files};
use crate::cancel::Cancellation;
use crate::file_change::Change;
use crate::json::Value;
use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

impl Tools {
    /// One file through the write or edit route. `base` is the root of a
    /// file outside the working folder.
    pub(super) fn change_file(
        &self,
        name: &str,
        arguments: &Value,
        base: Option<&Path>,
        cancellation: &Cancellation,
    ) -> Result<(Value, Option<Change>), String> {
        let (root, arguments) = match base {
            Some(base) => (
                base.to_path_buf(),
                Cow::Owned(self.absolute_arguments(arguments)?),
            ),
            None => self.file_arguments(arguments, name == "write")?,
        };
        if name == "write" {
            files::write_with_change(&root, &arguments, cancellation)
        } else {
            files::edit_with_diagnostics(&root, &arguments, cancellation, &self.outputs.redactor())
        }
    }

    /// Each file in call order, each with its own result.
    pub(super) fn edit_files(
        &self,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<(Value, Option<Change>), String> {
        let files = edit::files(arguments)?.unwrap_or_default();
        self.distinct(&files)?;
        let mut results = Vec::with_capacity(files.len());
        let mut changes = Vec::new();
        for (path, entry) in files {
            let base = self.outside_base(path, false);
            let (result, change) = self
                .change_file("edit", entry, base.as_deref(), cancellation)
                .unwrap_or_else(|error| (Value::object([("error", Value::string(error))]), None));
            if let Some(change) = change {
                changes.push((path.to_owned(), change));
            }
            results.push(named(path, result));
        }
        Ok((
            Value::object([("files", Value::Array(results))]),
            Change::several(changes),
        ))
    }

    /// Two spellings of one file would split its replacements across entries
    /// that apply separately, so the call is refused before any file changes.
    fn distinct(&self, files: &[(&str, &Value)]) -> Result<(), String> {
        let mut seen: Vec<(PathBuf, &str)> = Vec::with_capacity(files.len());
        for &(path, _) in files {
            let candidate = if let Some(alias) = self.temporary_alias(path) {
                let Ok(area) = self.temporary() else {
                    continue;
                };
                let Ok((_, file)) = area.file(&alias, false) else {
                    continue;
                };
                file
            } else {
                self.root.join(path)
            };
            let Ok(resolved) = fs::canonicalize(candidate) else {
                continue;
            };
            if let Some((_, first)) = seen.iter().find(|(file, _)| *file == resolved) {
                return Err(format!(
                    "files names one file twice, as {first} and {path}; put all of its replacements in one entry"
                ));
            }
            seen.push((resolved, path));
        }
        Ok(())
    }
}

/// A file's result under the path the call gave.
fn named(path: &str, result: Value) -> Value {
    let Value::Object(mut fields) = result else {
        return result;
    };
    fields.insert("path".into(), Value::string(path));
    Value::Object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;

    #[test]
    fn multi_file_edit_rejects_duplicate_temporary_paths() {
        let project = Directory::new();
        let temp = Directory::new();
        let mut tools = Tools::new(project.path()).unwrap();
        let session = crate::storage::identifier();
        let area = crate::scratch::Area::new(
            temp.path(),
            temp.path().join("tmp"),
            project.path().to_path_buf(),
            &session,
        )
        .unwrap();
        tools.configure_temporary(area);
        let written = tools.execute(
            "write",
            &Value::object([
                ("path", Value::string("tmp:notes.txt")),
                ("content", Value::string("before\n")),
            ])
            .encode(),
        );
        assert!(written.get("error").is_none(), "{written:?}");
        let edit_entry = |path: &str, old: &str, new: &str| {
            Value::object([
                ("path", Value::string(path)),
                (
                    "edits",
                    Value::Array(vec![Value::object([
                        ("old_text", Value::string(old)),
                        ("new_text", Value::string(new)),
                    ])]),
                ),
            ])
        };
        let absolute = temp.path().join("tmp/notes.txt");
        let absolute = absolute.to_string_lossy().into_owned();
        let result = tools.execute(
            "edit",
            &Value::object([(
                "files",
                Value::Array(vec![
                    edit_entry("tmp:notes.txt", "before", "one"),
                    edit_entry(&absolute, "before", "two"),
                ]),
            )])
            .encode(),
        );
        assert!(
            result
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains("names one file twice")),
            "{result:?}"
        );
    }
}
