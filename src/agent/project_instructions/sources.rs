//! Where instruction files can be, found from the filesystem alone: version
//! control markers play no part, so a folder behaves the same whether or not
//! it is a repository, worktree or submodule.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub(super) const FILE_NAME: &str = "AGENTS.md";

/// Dependency and working-file folders hold other projects' material, such
/// as packages or temporary checkouts. Rules never cross them: below the
/// working directory they are not entered, and a launch inside one inherits
/// nothing from beyond it.
const FOREIGN: &[&str] = &[".git", ".tmp", "node_modules", ".venv", "vendor"];

fn foreign(directory: &Path) -> bool {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            if cfg!(windows) {
                FOREIGN
                    .iter()
                    .any(|foreign| name.eq_ignore_ascii_case(foreign))
            } else {
                FOREIGN.contains(&name)
            }
        })
}

/// Enclosing directories whose files apply to the whole working directory,
/// outermost first. The climb stops at the user's home when the working
/// directory is inside it, and otherwise at the filesystem root.
pub(super) fn ancestors(root: &Path) -> Vec<PathBuf> {
    let ceiling = ceiling(root);
    let mut found = Vec::new();
    if foreign(root) {
        return found;
    }
    let mut current = root;
    while Some(current) != ceiling.as_deref() {
        let Some(parent) = current.parent() else {
            break;
        };
        if foreign(parent) {
            break;
        }
        found.push(parent.to_path_buf());
        current = parent;
    }
    found.reverse();
    found
}

fn ceiling(root: &Path) -> Option<PathBuf> {
    // Test fixtures live inside this repository; its own rules must not
    // reach them.
    #[cfg(test)]
    if let Ok(base) = fs::canonicalize(crate::test_support::fixture_base())
        && root.starts_with(&base)
    {
        return Some(base);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = fs::canonicalize(home).ok()?;
    root.starts_with(&home).then_some(home)
}

/// Resolve an address as far as its existing ordinary directories, without
/// crossing unrelated directories or following links below the workspace.
pub(super) fn chain(root: &Path, address: &Path) -> Vec<PathBuf> {
    let mut directory = root.to_path_buf();
    for component in address.components() {
        match component {
            Component::Normal(name) => {
                let child = directory.join(name);
                if foreign(&child)
                    || !fs::symlink_metadata(&child)
                        .is_ok_and(|metadata| crate::disk::ordinary_directory(&metadata))
                {
                    break;
                }
                directory = child;
            }
            Component::ParentDir if directory != root => {
                directory.pop();
            }
            Component::CurDir => {}
            _ => return Vec::new(),
        }
    }
    if directory == root {
        return Vec::new();
    }
    // Use stored names to deduplicate aliases on case-insensitive volumes.
    let directory = fs::canonicalize(&directory).unwrap_or(directory);
    let Ok(relative) = directory.strip_prefix(root) else {
        return Vec::new();
    };
    let mut current = PathBuf::new();
    let mut found = Vec::new();
    for component in relative.components() {
        current.push(component);
        if foreign(&current) {
            break;
        }
        found.push(current.clone());
    }
    found
}

/// One instruction file, `None` when it is absent or empty. A linked file
/// must resolve inside `allowed`.
pub(super) fn read(allowed: &Path, path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not inspect {}: {error}", path.display())),
    }
    let resolved = match fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == ErrorKind::NotFound && vanished(path) => return Ok(None),
        Err(error) => return Err(format!("Could not resolve {}: {error}", path.display())),
    };
    if !resolved.starts_with(allowed) {
        return Err(format!(
            "{} must resolve inside {}",
            path.display(),
            allowed.display()
        ));
    }
    let metadata = match fs::metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound && vanished(path) => return Ok(None),
        Err(error) => return Err(format!("Could not inspect {}: {error}", path.display())),
    };
    if !metadata.is_file() {
        return Err(format!(
            "{} must be a regular UTF-8 text file",
            path.display()
        ));
    }
    let mut text = match fs::read_to_string(resolved) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound && vanished(path) => return Ok(None),
        Err(error) if error.kind() == ErrorKind::InvalidData => {
            return Err(format!("{} must contain valid UTF-8 text", path.display()));
        }
        Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
    };
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Ok((!text.trim().is_empty()).then_some(text))
}

fn vanished(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}
