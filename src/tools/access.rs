//! File roots for user-selected modes. The file readers still enforce the
//! root when opening the file, including after a symlink change.
use super::{Tools, attachment, files};
use crate::{json::Value, mode::Mode};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod windows_path;
#[cfg(windows)]
pub(super) use windows_path::foreign_unc;

#[cfg(not(windows))]
pub(super) fn foreign_unc(_root: &Path, _path: &Path) -> bool {
    false
}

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
    pub(super) fn file_tool_base(
        &self,
        mode: Mode,
        name: &str,
        path: Option<&str>,
    ) -> Result<Option<PathBuf>, ()> {
        // The own-area check is lexical too; its resolvers enforce a
        // separate root (including for an absolute temporary-area alias).
        let path = path.filter(|path| !self.own_area(path));
        select_base(&self.root, mode, name, path, |path, directory| {
            self.outside_base(path, directory)
        })
    }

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

    /// Lexically recognize references and Jecode's own storage. Their tools
    /// check the actual paths; edits there change no project.
    pub(super) fn own_area(&self, path: &str) -> bool {
        self.temporary_alias(path).is_some()
            || AgentReference::parse(path).is_some()
            || attachment::is_reference(path)
            || crate::output::is_reference(path)
    }
}

fn select_base(
    root: &Path,
    mode: Mode,
    name: &str,
    path: Option<&str>,
    outside: impl FnOnce(&str, bool) -> Option<PathBuf>,
) -> Result<Option<PathBuf>, ()> {
    let Some(path) = path else { return Ok(None) };
    let directory = match name {
        "list" | "search" => true,
        "read" | "write" | "edit" => false,
        _ => return Ok(None),
    };
    // Resolving a remote name can contact its host before the usual root
    // check. Reject a foreign UNC name by syntax alone, even if it is missing.
    if mode == Mode::Inspect && foreign_unc(root, Path::new(path)) {
        return Err(());
    }
    let base = outside(path, directory);
    if mode == Mode::Inspect && base.is_some() {
        return Err(());
    }
    Ok(base)
}

/// The canonical path, or where a new file and its missing parents would go.
fn resolve(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().or_else(|| {
        let parent = files::resolve_directory(path.parent()?).ok()?;
        Some(parent.join(path.file_name()?))
    })
}

#[cfg(all(test, windows))]
#[test]
fn inspect_file_dispatch_does_not_resolve_foreign_unc_paths() {
    let root = Path::new(r"C:\workspace");
    let unc = r"\\audit-a.invalid\share\workspace\file";
    for (name, dir) in [("read", false), ("list", true), ("search", true)] {
        assert_eq!(
            select_base(root, Mode::Inspect, name, Some(unc), |_, _| panic!(
                "would resolve UNC"
            )),
            Err(()),
        );
        assert_eq!(
            select_base(root, Mode::Full, name, Some(unc), |path, directory| {
                assert_eq!((path, directory), (unc, dir));
                Some(root.to_path_buf())
            }),
            Ok(Some(root.to_path_buf())),
        );
    }
    let unc_root = Path::new(r"\\?\UNC\audit-a.invalid\share\workspace");
    assert_eq!(
        select_base(unc_root, Mode::Inspect, "read", Some(unc), |_, _| None),
        Ok(None)
    );
    assert_eq!(
        select_base(root, Mode::Inspect, "read", Some("file"), |_, _| None),
        Ok(None)
    );
    assert_eq!(
        select_base(
            root,
            Mode::Inspect,
            "read",
            Some(r"C:\other\file"),
            |_, _| Some(root.to_path_buf())
        ),
        Err(())
    );
}
