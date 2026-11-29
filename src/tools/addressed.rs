//! Directories a call names explicitly, so the project instructions for them
//! can join the conversation. This is instruction scope, not permission: it
//! never decides whether a call may run, and a refused call still names its
//! path.

use super::{Tools, edit};
use crate::json::{self, Value};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

impl Tools {
    /// Directories below the working directory that a call names, relative to
    /// it. A file names its folder. Search results, command text and Jecode's
    /// own storage name nothing.
    pub fn addressed_directories(&self, name: &str, arguments: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        self.collect(name, arguments, true, &mut found);
        found
    }

    /// The directory named by the path as written. A link names its containing
    /// directory without bringing the target's rules into scope.
    pub fn named_directory(&self, path: &str) -> Option<PathBuf> {
        if self.own_area(path) {
            return None;
        }
        let relative = addressed_suffix(&self.root, Path::new(path))?;
        let mut directory = self.root.clone();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            match part {
                Component::Normal(name) => {
                    let entry = directory.join(name);
                    let names_directory = match fs::symlink_metadata(&entry) {
                        Ok(metadata) => crate::disk::ordinary_directory(&metadata),
                        Err(error) => error.kind() == ErrorKind::NotFound && parts.peek().is_some(),
                    };
                    if !names_directory {
                        break;
                    }
                    directory = entry;
                }
                Component::ParentDir if directory != self.root => {
                    directory.pop();
                }
                Component::CurDir => {}
                _ => return None,
            }
        }
        // Keep the filesystem's spelling so aliases by case don't duplicate
        // rules on case-insensitive volumes. The walk above stopped at links.
        let directory = super::access::resolve(&directory).unwrap_or(directory);
        let relative = directory.strip_prefix(&self.root).ok()?;
        (!relative.as_os_str().is_empty()).then(|| relative.to_path_buf())
    }

    fn collect(&self, name: &str, arguments: &str, steps: bool, found: &mut Vec<PathBuf>) {
        let arguments =
            super::coerce::arguments(name, arguments).unwrap_or_else(|| arguments.to_owned());
        let Ok(arguments) = json::parse(&arguments) else {
            return;
        };
        let mut note = |path: &str| found.extend(self.named_directory(path));
        let path = arguments.get("path").and_then(Value::as_str);
        match name {
            "read" | "list" | "search" | "write" | "edit" => {
                path.into_iter().for_each(&mut note);
                let paths = arguments.get("paths").and_then(Value::as_array);
                paths
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .for_each(&mut note);
                if let Ok(Some(files)) = edit::files(&arguments) {
                    files.into_iter().for_each(|(path, _)| note(path));
                }
            }
            "exec" => {
                arguments
                    .get("cwd")
                    .and_then(Value::as_str)
                    .into_iter()
                    .for_each(&mut note);
            }
            "steps" if steps => {
                let entries = arguments.get("steps").and_then(Value::as_array);
                for step in entries.into_iter().flatten() {
                    let Some(tool) = step.get("tool").and_then(Value::as_str) else {
                        continue;
                    };
                    let arguments = match step.get("arguments") {
                        Some(Value::String(text)) => text.clone(),
                        Some(value @ Value::Object(_)) => value.encode(),
                        _ => continue,
                    };
                    self.collect(tool, &arguments, false, found);
                }
            }
            _ => {}
        }
    }
}

fn addressed_suffix<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    if !path.is_absolute() {
        return Some(path);
    }
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative);
    }
    // Only the prefix reaching the workspace may use an alias, for example
    // an absolute Windows path without the canonical verbatim prefix.
    let ancestors = path.ancestors().skip(1).collect::<Vec<_>>();
    for prefix in ancestors.into_iter().rev() {
        if fs::canonicalize(prefix).is_ok_and(|resolved| resolved == root) {
            return path.strip_prefix(prefix).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests;
