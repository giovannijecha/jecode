//! Paths a call names explicitly, so their project instructions
//! can join the conversation. This is instruction scope, not permission: it
//! never decides whether a call may run. A refused call can still name paths
//! within the workspace, but never triggers a lookup on a foreign UNC share.

use super::Tools;
use crate::json::{self, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};

impl Tools {
    /// Workspace-relative paths that a call explicitly names. Search results,
    /// command text and Jecode's own storage name nothing.
    pub fn addressed_paths(&self, name: &str, arguments: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        self.collect(name, arguments, &mut found);
        found
    }

    /// The named path as written. Its suffix stays intact during replay even
    /// when the file or directory has been removed.
    pub fn addressed_path(&self, path: &str) -> Option<PathBuf> {
        if self.own_area(path) {
            return None;
        }
        let relative = addressed_suffix(&self.root, Path::new(path), |prefix| {
            fs::canonicalize(prefix).ok()
        })?;
        relative
            .components()
            .any(|component| matches!(component, Component::Normal(_)))
            .then(|| relative.to_path_buf())
    }

    fn collect(&self, name: &str, arguments: &str, found: &mut Vec<PathBuf>) {
        let Ok(mut arguments) = json::parse(arguments) else {
            return;
        };
        super::coerce::recorded(name, &mut arguments);
        let mut note = |path: &str| found.extend(self.addressed_path(path));
        let path = arguments.get("path").and_then(Value::as_str);
        match name {
            "read" | "list" | "search" | "write" | "edit" => {
                path.into_iter().for_each(&mut note);
            }
            "execute" => {
                arguments
                    .get("cwd")
                    .and_then(Value::as_str)
                    .into_iter()
                    .for_each(&mut note);
            }
            _ => {}
        }
    }
}

fn addressed_suffix<'a>(
    root: &Path,
    path: &'a Path,
    mut resolve: impl FnMut(&Path) -> Option<PathBuf>,
) -> Option<&'a Path> {
    if super::access::foreign_unc(root, path) {
        return None;
    }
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
        if resolve(prefix).is_some_and(|resolved| resolved == root) {
            return path.strip_prefix(prefix).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests;
