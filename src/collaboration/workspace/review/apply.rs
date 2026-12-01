use super::super::{
    install,
    revisions::{Pending, Revisions},
};
use super::{Entry, Workspace, files};
use std::fs;
use std::path::Path;

use files::Fingerprint;

/// Apply a selected path. A separate error can be returned after the path was
/// installed if saving or cleaning up its integration intent failed.
pub(super) fn install(
    workspace: &Workspace,
    entry: &Entry,
    revisions: &mut Revisions,
) -> Result<Option<String>, String> {
    let name = &entry.path;
    let destination = files::path(&workspace.project, name)?;
    match &entry.child {
        Fingerprint::Link { .. } => Err("Link integration requires coordinator handling".into()),
        Fingerprint::Directory { mode } => {
            if !matches!(
                entry.current,
                Fingerprint::Absent | Fingerprint::Directory { .. }
            ) {
                return Err("Replacement of a non-directory requires coordinator handling".into());
            }
            create_parents(&workspace.project, name)?;
            check_copies(workspace, entry, "Directory changed before installation")?;
            if matches!(entry.current, Fingerprint::Absent) {
                fs::create_dir(&destination).map_err(|error| error.to_string())?;
            } else if let Fingerprint::Directory { mode: current_mode } = entry.current {
                #[cfg(unix)]
                let unblocks_children = current_mode & 0o200 == 0 && mode & 0o200 != 0;
                #[cfg(not(unix))]
                let unblocks_children = current_mode != 0 && *mode == 0;
                if unblocks_children {
                    files::apply_mode(&destination, *mode)?;
                }
            }
            Ok(None)
        }
        Fingerprint::Absent => match entry.current {
            Fingerprint::Directory { .. } => {
                check_copies(
                    workspace,
                    entry,
                    "Workspace or project changed before deletion",
                )?;
                fs::remove_dir(&destination).map_err(|error| error.to_string())?;
                Ok(None)
            }
            Fingerprint::Link { .. } => {
                Err("Deletion of a link requires coordinator handling".into())
            }
            Fingerprint::Absent => Ok(None),
            Fingerprint::File { .. } => {
                let staging = crate::disk::temporary_beside(&destination);
                #[allow(unused_mut)]
                let mut directory = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    directory.mode(0o700);
                }
                if crate::disk::metadata_if_present(&staging)
                    .map_err(|error| error.to_string())?
                    .is_some()
                {
                    return Err(format!("Deletion staging already exists for {name}"));
                }
                let pending = Pending::new(name, &staging, &entry.current, &entry.child);
                recorded(workspace, revisions, pending, || {
                    directory
                        .create(&staging)
                        .map_err(|error| format!("Could not stage deletion of {name}: {error}"))?;
                    check_copies(
                        workspace,
                        entry,
                        "Workspace or project changed before deletion",
                    )?;
                    fs::rename(&destination, staging.join("original"))
                        .map_err(|error| format!("Could not delete {name}: {error}"))
                })
            }
        },
        Fingerprint::File { mode, .. } => {
            if !matches!(
                entry.current,
                Fingerprint::File { .. } | Fingerprint::Absent
            ) {
                return Err("Replacement of a non-file requires coordinator handling".into());
            }
            let source = files::path(&workspace.root, name)?;
            create_parents(&workspace.project, name)?;
            let input = fs::File::open(&source).map_err(|error| error.to_string())?;
            let mut staged = install::stage(&destination, input, *mode)
                .map_err(|error| format!("Could not stage {name}: {error}"))?;
            // An intent may only name staged bytes that match the review:
            // recovery refuses to discard a stage it cannot account for.
            if !staged.matches(&entry.child)? {
                return Err("Staged file changed before installation".into());
            }
            let pending = Pending::new(name, staged.temporary(), &entry.current, &entry.child);
            staged.keep_for_recovery();
            recorded(workspace, revisions, pending, || {
                check_copies(workspace, entry, "File changed before installation")?;
                staged
                    .install()
                    .map_err(|error| format!("Could not install {name}: {error}"))
            })
        }
    }
}

fn check_copies(workspace: &Workspace, entry: &Entry, error: &str) -> Result<(), String> {
    if files::observe(&workspace.root, &entry.path)? != entry.child
        || files::observe(&workspace.project, &entry.path)? != entry.current
    {
        return Err(error.into());
    }
    Ok(())
}

fn recorded(
    workspace: &Workspace,
    revisions: &mut Revisions,
    pending: Pending,
    operation: impl FnOnce() -> Result<(), String>,
) -> Result<Option<String>, String> {
    revisions.begin(workspace, pending)?;
    let result = operation();
    let finished = revisions.finish(workspace, result.is_ok());
    match (result, finished) {
        (Ok(()), finished) => Ok(finished.err()),
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(state_error)) => Err(format!("{error}. {state_error}")),
    }
}

fn create_parents(root: &Path, name: &str) -> Result<(), String> {
    let mut path = root.to_path_buf();
    for part in name
        .split('/')
        .take(name.split('/').count().saturating_sub(1))
    {
        path.push(part);
        match crate::disk::metadata_if_present(&path).map_err(|error| error.to_string())? {
            Some(metadata) if crate::disk::ordinary_directory(&metadata) => {}
            Some(_) => return Err(format!("{name} has a linked or non-directory parent")),
            None => fs::create_dir(&path).map_err(|error| error.to_string())?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
