//! File roots for user-selected modes. The file readers still enforce the
//! root when opening the file, including after a symlink change.
use super::{Tools, attachment, files};
use crate::json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// References that require the agent's state, not a file worker.
pub(crate) enum AgentReference<'a> {
    History(&'a str),
    Skill(&'a str),
}

impl<'a> AgentReference<'a> {
    /// Classifies the string `path` by namespace only. This does not validate
    /// the reference suffix or check for the retired `paths` argument.
    pub(crate) fn from_args(args: &'a Value) -> Option<Self> {
        Self::parse(args.get("path")?.as_str()?)
    }

    pub(super) fn parse(path: &'a str) -> Option<Self> {
        match path.split_once(':')?.0 {
            "history" => Some(Self::History(path)),
            "skill" => Some(Self::Skill(path)),
            _ => None,
        }
    }
}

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

    /// Resolve relative names from the original project, never the outside base.
    /// The file tool checks that the target still belongs to that base.
    pub(super) fn absolute_arguments(&self, arguments: &Value) -> Result<Value, String> {
        let target = self.root.join(super::required_string(arguments, "path")?);
        let path = target.to_str().ok_or("Path is not UTF-8")?;
        let mut arguments = arguments.clone();
        if let Value::Object(fields) = &mut arguments {
            fields.insert("path".into(), Value::string(path));
        }
        Ok(arguments)
    }

    /// Jecode's own areas: references, session history and temporary
    /// storage. Their tools check them; edits there change no project.
    pub(super) fn own_area(&self, path: &str) -> bool {
        self.temporary_alias(path).is_some()
            || AgentReference::parse(path).is_some()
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
