//! Collect assets against a session and its retained collaborator journals.

use super::{Pool, references};
use crate::disk;
use crate::storage::layout;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, ReadDir};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// A recent unreferenced asset may belong to another process's unsaved draft.
const GRACE: Duration = Duration::from_secs(600);

impl Pool {
    /// Roll back just this import, not other expired assets. An unreadable
    /// journal (including a retained child's) is not evidence of no references.
    pub(crate) fn discard_unreferenced(
        &self,
        session: &Path,
        ids: &[String],
    ) -> Result<(), String> {
        if self.directory != session.join(layout::ATTACHMENTS) || ids.is_empty() {
            return Ok(());
        }
        self.verify_directory()?;
        let mut referenced = BTreeSet::new();
        collect_references(session, &mut referenced)?;
        for id in ids {
            if !referenced.contains(id) {
                self.remove(id)?;
            }
        }
        if fs::remove_dir(&self.directory).is_ok() {
            let _ = fs::remove_dir(session);
        }
        Ok(())
    }

    /// Removes assets no session file, live state or recent import refers to.
    /// `released` assets skip the grace period: their owner was deleted.
    pub fn collect(
        &self,
        sessions: &Path,
        live: &BTreeSet<String>,
        released: &BTreeSet<String>,
    ) -> Result<usize, String> {
        self.collect_inner(sessions, live, Some(released), false)
    }

    /// Removes every unreferenced asset owned by a deleted session immediately,
    /// while still protecting `live` references and retained collaborator files.
    /// Skips the session's own journal and sidecars so callers can run this
    /// before removing the journal last.
    pub(crate) fn collect_deleted_session(
        &self,
        session: &Path,
        live: &BTreeSet<String>,
    ) -> Result<usize, String> {
        self.collect_inner(session, live, None, true)
    }

    fn collect_inner(
        &self,
        sessions: &Path,
        live: &BTreeSet<String>,
        released: Option<&BTreeSet<String>>,
        excluding_session_records: bool,
    ) -> Result<usize, String> {
        self.check_scope()?;
        let Some(metadata) = disk::metadata_if_present(&self.directory)
            .map_err(|error| format!("Cannot inspect attachments: {error}"))?
        else {
            return Ok(0);
        };
        if !disk::ordinary_directory(&metadata) {
            return Err(format!(
                "Cannot inspect attachments: {} is not an ordinary directory",
                self.directory.display()
            ));
        }
        let entries = fs::read_dir(&self.directory)
            .map_err(|error| format!("Cannot inspect attachments: {error}"))?;
        // Finish reading every journal before removing anything. A missing or
        // unreadable child journal must not make its assets look unreferenced.
        let mut referenced = live.clone();
        if excluding_session_records {
            if directory(sessions, true)?.is_some() {
                collect_collaboration(&sessions.join(layout::COLLABORATION), &mut referenced)?;
            }
        } else {
            collect_references(sessions, &mut referenced)?;
        }

        let now = SystemTime::now();
        // The youngest entry of an asset decides its age.
        let mut ages = BTreeMap::<String, Duration>::new();
        for entry in entries {
            let entry = entry.map_err(|error| format!("Cannot inspect attachments: {error}"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.split('.').next().unwrap_or_default().to_owned();
            if !super::super::valid_id(&id) {
                continue;
            }
            let age = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .unwrap_or_default();
            ages.entry(id)
                .and_modify(|current| *current = (*current).min(age))
                .or_insert(age);
        }
        ages.retain(|id, age| {
            !referenced.contains(id) && released.is_none_or(|ids| ids.contains(id) || *age >= GRACE)
        });
        // A bad sidecar must not be discovered after deleting its payload or
        // earlier assets in the same batch.
        for id in ages.keys() {
            self.check_sidecars(id, false)?;
            let path = self.directory.join(id);
            if let Some(meta) = disk::metadata_if_present(&path).map_err(inspect_error)?
                && disk::linked(&meta)
            {
                return Err(format!("Attachment entry {id} is a link or reparse point"));
            }
        }
        let mut removed = 0;
        for id in ages.keys() {
            if self.remove(id)? {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// Reads every record in a session folder that can name an asset: its journal
/// and sidecars, its retained collaborator records and its collaborators' own
/// sessions.
fn collect_references(session: &Path, referenced: &mut BTreeSet<String>) -> Result<(), String> {
    if directory(session, true)?.is_none() {
        return Ok(());
    }
    collect_session(session, referenced)
}

/// One session's own records; its saved outputs, attachments and temporary
/// files are not records, and its lock holds nothing.
fn collect_session(session: &Path, referenced: &mut BTreeSet<String>) -> Result<(), String> {
    for entry in directory(session, false)?.expect("required directory") {
        let entry = entry.map_err(inspect_error)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        match name.as_str() {
            layout::LOCK | layout::ATTACHMENTS | layout::OUTPUTS | layout::TEMPORARY => {}
            layout::COLLABORATION => collect_collaboration(&entry.path(), referenced)?,
            _ => read_file(&entry.path(), referenced)?,
        }
    }
    Ok(())
}

/// Only retained parent records and the collaborators' own sessions can
/// reference assets. Never scan historical project copies for records.
fn collect_collaboration(
    collaboration: &Path,
    referenced: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some(entries) = directory(collaboration, true)? else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry.map_err(inspect_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == layout::CHILD_HOME {
            collect_child_home(&entry.path(), referenced)?;
        } else if name.starts_with("parent-") && name.ends_with(".json") {
            read_file(&entry.path(), referenced)?;
        }
    }
    Ok(())
}

fn collect_child_home(home: &Path, referenced: &mut BTreeSet<String>) -> Result<(), String> {
    let Some(_) = directory(home, true)? else {
        return Ok(());
    };
    let Some(sessions) = directory(&home.join(layout::SESSIONS), true)? else {
        return Ok(());
    };
    for entry in sessions {
        let entry = entry.map_err(inspect_error)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if crate::storage::valid_id(&name) {
            collect_session(&path, referenced)?;
        }
    }
    Ok(())
}

fn directory(path: &Path, optional: bool) -> Result<Option<ReadDir>, String> {
    let metadata = match disk::metadata_if_present(path).map_err(inspect_error)? {
        Some(metadata) => metadata,
        None if optional => return Ok(None),
        None => {
            return Err(format!(
                "Cannot inspect sessions: {} is missing",
                path.display()
            ));
        }
    };
    if !disk::ordinary_directory(&metadata) {
        return Err(format!(
            "Cannot inspect sessions: {} is not an ordinary directory",
            path.display()
        ));
    }
    fs::read_dir(path).map(Some).map_err(inspect_error)
}

fn read_file(path: &Path, referenced: &mut BTreeSet<String>) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(inspect_error)?;
    if disk::linked(&metadata) {
        return Err(format!(
            "Cannot inspect sessions: {} is a link or reparse point",
            path.display()
        ));
    }
    if metadata.is_dir() {
        if path.extension().and_then(|extension| extension.to_str()) == Some("jsonl") {
            return Err(format!(
                "Cannot inspect sessions: {} is not a file",
                path.display()
            ));
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(format!(
            "Cannot inspect sessions: {} is not a regular file",
            path.display()
        ));
    }
    referenced.extend(references(&fs::read(path).map_err(inspect_error)?));
    Ok(())
}

fn inspect_error(error: std::io::Error) -> String {
    format!("Cannot inspect sessions: {error}")
}

#[cfg(test)]
mod tests;
