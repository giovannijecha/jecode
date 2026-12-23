//! Inspect session scratch space without creating areas, opening conversations
//! or relying on summary caches. Retained child sessions can outlive the parent.
use super::{Store, delete::inspect_owned, journal, layout, storage::SessionLock, valid_id};
use crate::{disk, scratch};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Inventory {
    pub areas: Vec<(String, scratch::Info)>,
    pub warnings: Vec<String>,
}

/// The prepared entries and their writer locks live through confirmation.
pub(crate) struct Cleanup {
    removal: scratch::Removal,
    locks: Vec<SessionLock>,
}

impl Cleanup {
    pub fn contents(&self) -> Result<(usize, usize, u64), String> {
        self.removal.contents()
    }

    pub fn references(&self) -> impl Iterator<Item = String> + '_ {
        self.removal.references()
    }

    pub fn clean(self) -> Result<(), String> {
        if self.locks.is_empty() {
            return Err("A preview cannot remove files".into());
        }
        self.removal.clean()
    }
}

impl Store {
    pub(crate) fn temporary_inventory(&self) -> Result<Inventory, String> {
        let mut inventory = Inventory::default();
        for id in names(self.home(), self.bucket(), valid_id)? {
            let parent = self.session_directory(&id);
            inventory.measure(self, &id, &parent, &id, false);
            let children = self.collaborator_home(&id).join(layout::SESSIONS);
            let buckets = match names(self.home(), &children, layout::bucket_name) {
                Ok(names) => names,
                Err(error) => {
                    inventory
                        .warnings
                        .push(format!("{id} collaborators: {error}"));
                    continue;
                }
            };
            for name in buckets {
                let bucket = children.join(name);
                match names(self.home(), &bucket, valid_id) {
                    Ok(ids) => {
                        for child in ids {
                            let target = format!("{id}/{child}");
                            inventory.measure(self, &target, &bucket.join(&child), &child, true);
                        }
                    }
                    Err(error) => inventory
                        .warnings
                        .push(format!("{id} collaborators: {error}")),
                }
            }
        }
        inventory
            .areas
            .sort_by(|(a, x), (b, y)| y.bytes.cmp(&x.bytes).then(a.cmp(b)));
        inventory.warnings.sort();
        Ok(inventory)
    }

    pub(crate) fn prepare_temporary(
        &self,
        parent: &str,
        child: Option<&str>,
        lock: bool,
    ) -> Result<Cleanup, String> {
        if !valid_id(parent) || child.is_some_and(|id| !valid_id(id)) {
            return Err("Invalid session identifier".into());
        }
        let mut locks = Vec::new();
        let mut session = self.session_directory(parent);
        inspect_owned(self.home(), &session)?;
        if child.is_none() {
            check_saved(&session)?;
        }
        if lock {
            locks.push(SessionLock::acquire(&session, false)?);
        }
        if let Some(id) = child {
            let children = self.collaborator_home(parent).join(layout::SESSIONS);
            let mut found = None;
            for bucket in names(self.home(), &children, layout::bucket_name)? {
                let path = children.join(bucket).join(id);
                inspect_owned(self.home(), &path)?;
                if present(&path)? && found.replace(path).is_some() {
                    return Err("Ambiguous collaborator session ID; nothing was removed".into());
                }
            }
            session = found.ok_or("Collaborator session not found")?;
            check_saved(&session)?;
            if lock {
                locks.push(SessionLock::acquire(&session, false)?);
            }
        }
        let id = child.unwrap_or(parent);
        let root = session.join(layout::TEMPORARY);
        inspect_owned(self.home(), &root)?;
        if !present(&root)? {
            return Err("No temporary area for this session".into());
        }
        let project = self.recorded_project(&root, id, child.is_some())?;
        // Match the exact saved identity without resolving a project path
        // that may no longer exist. Never repair or append to the journal.
        let journal = session.join(layout::JOURNAL);
        if let journal::Read::NoCheckpoint = journal::read_matching(&journal, id, |saved| {
            saved.as_os_str() == project.as_os_str()
        })? {
            return Err("No complete session checkpoint; nothing was removed".into());
        }
        let area = scratch::Area::new(self.home(), root, project, id)?;
        let removal = area
            .prepare_removal()?
            .ok_or("Temporary area disappeared")?;
        Ok(Cleanup { removal, locks })
    }

    fn recorded_project(&self, root: &Path, id: &str, child: bool) -> Result<PathBuf, String> {
        let project = scratch::recorded_project(root, id)?;
        let matches = if child {
            let bucket = root.ancestors().nth(2).and_then(Path::file_name);
            layout::bucket(self.home(), &project).file_name() == bucket
        } else {
            project.as_os_str() == self.directory().as_os_str()
        };
        if !project.is_absolute() || !matches {
            return Err("Temporary area belongs to another project".into());
        }
        Ok(project)
    }
}

impl Inventory {
    fn measure(&mut self, store: &Store, target: &str, session: &Path, id: &str, child: bool) {
        let root = session.join(layout::TEMPORARY);
        let inspect = || -> Result<_, String> {
            inspect_owned(store.home(), &root)?;
            if !present(&root)? {
                return Ok(None);
            }
            let project = store.recorded_project(&root, id, child)?;
            let area = scratch::Area::new(store.home(), root, project, id)?;
            if let Err(error) = check_saved(session) {
                self.warnings.push(format!("{target}: {error}"));
            }
            area.existing_inventory().map(Some)
        };
        match inspect() {
            Ok(Some(info)) => self.areas.push((target.to_owned(), info)),
            Ok(None) => (),
            Err(error) => self.warnings.push(format!("{target}: {error}")),
        }
    }
}

// `/tmp` alone can create an area before a conversation is saved or locked.
fn check_saved(session: &Path) -> Result<(), String> {
    for name in [layout::JOURNAL, layout::LOCK] {
        let metadata =
            disk::metadata_if_present(&session.join(name)).map_err(|error| error.to_string())?;
        if !metadata.is_some_and(|m| m.is_file() && !disk::linked(&m)) {
            return Err(format!(
                "Missing or unsafe {name}; cleanup requires a saved session"
            ));
        }
    }
    Ok(())
}

fn present(path: &Path) -> Result<bool, String> {
    disk::metadata_if_present(path)
        .map(|m| m.is_some())
        .map_err(|error| error.to_string())
}

/// Only descend through known layout components, never through arbitrary
/// subtrees such as saved outputs, historical copies or another temporary area.
fn names(home: &Path, directory: &Path, accept: fn(&str) -> bool) -> Result<Vec<String>, String> {
    inspect_owned(home, directory)?;
    if !present(directory)? {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if let Ok(name) = entry.file_name().into_string()
            && accept(&name)
        {
            names.push(name);
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
