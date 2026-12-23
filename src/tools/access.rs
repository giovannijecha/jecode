//! File roots for user-selected modes. The file readers still enforce the
//! root when opening the file, including after a symlink change.
use super::{Tools, attachment, files};
use crate::json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

impl Tools {
    /// A Full call may use an outside directory as its own file-tool root.
    pub(crate) fn outside_base(&self, path: &str, directory: bool) -> Option<PathBuf> {
        if self.own_area(path) {
            return None;
        }
        let resolved = resolve(&self.root.join(path))?;
        if resolved.starts_with(&self.root) {
            return None;
        }
        if directory && resolved.is_dir() {
            Some(resolved)
        } else {
            Some(
                resolved
                    .parent()
                    .map_or_else(|| resolved.clone(), Path::to_path_buf),
            )
        }
    }

    /// Rebase the original path so it cannot resolve relative to a different root.
    pub(super) fn rebase(&self, base: &Path, arguments: &Value) -> Value {
        let mut arguments = arguments.clone();
        let relative = arguments
            .get("path")
            .and_then(Value::as_str)
            .and_then(|path| resolve(&self.root.join(path)))
            .and_then(|resolved| {
                let relative = resolved.strip_prefix(base).ok()?;
                Some(if relative.as_os_str().is_empty() {
                    ".".to_owned()
                } else {
                    relative.to_string_lossy().into_owned()
                })
            });
        if let (Some(relative), Value::Object(fields)) = (relative, &mut arguments) {
            fields.insert("path".into(), Value::string(relative));
        }
        arguments
    }
    /// Jecode's own areas: references, session history and temporary
    /// storage. Their tools check them; edits there change no project.
    pub(super) fn own_area(&self, path: &str) -> bool {
        self.temporary_alias(path).is_some()
            || ["history:", "skill:"].iter().any(|p| path.starts_with(p))
            || attachment::is_reference(path)
            || crate::output::is_reference(path)
    }
}

/// The canonical path, or where a new file and its missing parents would go.
fn resolve(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().or_else(|| {
        let parent = files::resolve_directory(path.parent()?).ok()?;
        Some(parent.join(path.file_name()?))
    })
}
