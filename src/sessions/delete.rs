use super::{Document, Store, generated_id, layout, same_directory, valid_id};
use crate::tools::legacy;
use crate::{disk::owned, json::Value, output};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Default, Debug)]
pub(crate) struct DeleteReport {
    pub files: usize,
    pub directories: usize,
    pub retained_collaboration: Option<PathBuf>,
    /// Entries of the session folder that deletion does not own, left in place.
    pub kept: Vec<PathBuf>,
}

struct RetainedCollaboration {
    directory: PathBuf,
    manifest: PathBuf,
    bytes: Vec<u8>,
}

pub(crate) struct Removal {
    home: PathBuf,
    session: PathBuf,
    attachment_bucket: PathBuf,
    ancillary: Vec<PathBuf>,
    launches: Vec<legacy::Application>,
    durable: Option<PathBuf>,
    output: output::Removal,
    scratch: Option<owned::Removal>,
    collaboration: Option<RetainedCollaboration>,
    kept: Vec<PathBuf>,
    /// Attachments the deleted conversation sent; no grace period applies.
    released: BTreeSet<String>,
}

impl Store {
    /// Check the owned folders from the home down to session `id` before
    /// opening even the persistent lock file. This is also used when a fresh
    /// current handle needs its first lease.
    pub(super) fn deletion_scope(&self, id: &str) -> Result<(), String> {
        inspect_owned(self.home(), &self.session_directory(id))
    }

    /// Delete an inactive session while holding the same exclusive lease used
    /// by writers. The lock file remains in place for future lockers.
    pub(crate) fn delete(&self, id: &str) -> Result<DeleteReport, String> {
        if !valid_id(id) {
            return Err("Invalid session identifier".into());
        }
        self.deletion_scope(id)?;
        // A missing session gets no folder or lock; the load under the lease
        // below remains the authoritative check.
        if !self.journal_path(id).exists() {
            self.load(id)?;
        }
        let _lease = self.acquire(id)?;
        let (document, _) = self.load(id)?;
        self.delete_locked(&document, None::<fn()>, &BTreeSet::new())
    }

    /// All callers hold the exclusive lease. Check ownership before stopping
    /// anything, then inventory again after the last writer has stopped.
    pub(super) fn delete_locked(
        &self,
        document: &Document,
        stop_runtime: Option<impl FnOnce()>,
        live: &BTreeSet<String>,
    ) -> Result<DeleteReport, String> {
        let mut plan = self.removal(document)?;
        if stop_runtime.is_some() || !plan.launches.is_empty() {
            legacy::stop_all(&mut plan.launches)?;
            drop(plan);
            if let Some(stop) = stop_runtime {
                stop();
            }
            plan = self.removal(document)?;
        }
        plan.remove_with_live(live)
    }

    /// Called by the active handle while its existing lease and Live mutex are
    /// held. A fresh conversation need not have a checkpoint yet. Everything
    /// to remove is inspected before anything is removed.
    pub(super) fn removal(&self, document: &Document) -> Result<Removal, String> {
        if !valid_id(&document.id) || !same_directory(&document.directory, &self.directory) {
            return Err("Session identity or working directory changed".into());
        }
        let id = &document.id;
        self.deletion_scope(id)?;
        let session = self.session_directory(id);
        let entries = match fs::read_dir(&session) {
            Ok(entries) => entries
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("Could not inspect session directory: {error}"))?,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("Could not inspect session directory: {error}")),
        };
        let mut ancillary = Vec::new();
        let mut launches = Vec::new();
        let mut durable = None;
        let mut kept = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            match name.as_str() {
                layout::JOURNAL => {
                    inspect_file(&path)?;
                    durable = Some(path);
                }
                // The lock stays for other lockers; the owned folders are
                // inspected by their own removals below.
                layout::LOCK | layout::OUTPUTS | layout::TEMPORARY | layout::COLLABORATION => {}
                _ if legacy::is_record(&name) => {
                    match legacy::for_deletion(&path)? {
                        legacy::Record::Live(launch) => launches.push(launch),
                        legacy::Record::Ended => (),
                        legacy::Record::Foreign => {
                            kept.push(path);
                            continue;
                        }
                    }
                    ancillary.push(path);
                }
                _ if sidecar(&name) => {
                    inspect_file(&path)?;
                    ancillary.push(path);
                }
                _ => kept.push(path),
            }
        }
        // A fresh active session has no durable file. An inactive caller has
        // already loaded and validated its record before reaching this point.
        if durable.is_some() {
            self.load(id)?;
        }
        ancillary.sort();
        kept.sort();
        let output = output::prepare_removal(&self.bucket, &self.directory, id, document)?;
        let scratch = self.temporary_area(id)?.prepare_removal()?;
        let collaboration = RetainedCollaboration::prepare(&self.collaboration(id), document)?;
        // Draft attachments are left to the regular grace period: a fresh
        // conversation may inherit the draft before its first save.
        let released = document
            .messages
            .iter()
            .flat_map(|message| crate::attachments::references(message.encode().as_bytes()))
            .collect();
        Ok(Removal {
            home: self.home().to_path_buf(),
            session,
            attachment_bucket: self.attachment_bucket().to_path_buf(),
            released,
            ancillary,
            launches,
            durable,
            output,
            scratch,
            collaboration,
            kept,
        })
    }
}

impl Removal {
    #[cfg(test)]
    pub(crate) fn remove(self) -> Result<DeleteReport, String> {
        self.remove_with_live(&BTreeSet::new())
    }

    /// Retains collaborator records first. Temporary files go before outputs,
    /// so a blocked temporary file leaves saved results available; sidecars
    /// follow and the journal goes last, keeping the conversation retryable.
    pub(crate) fn remove_with_live(
        self,
        live_attachments: &BTreeSet<String>,
    ) -> Result<DeleteReport, String> {
        if !self.launches.is_empty() {
            return Err("A legacy application is still running; session was not deleted".into());
        }
        let mut report = DeleteReport::default();
        if let Some(collaboration) = &self.collaboration {
            inspect_owned(&self.home, &collaboration.directory)?;
            collaboration.save()?;
            report.retained_collaboration = Some(collaboration.directory.clone());
        }
        if let Some(scratch) = self.scratch {
            let removed = scratch.remove().map_err(incomplete)?;
            report.files += removed.files;
            report.directories += removed.directories;
        }
        let output = self.output.remove().map_err(incomplete)?;
        report.files += output.files;
        report.directories += output.directories;

        for path in self.ancillary.into_iter().chain(self.durable) {
            inspect_owned(&self.home, &self.session).map_err(incomplete)?;
            inspect_file(&path).map_err(incomplete)?;
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(legacy::is_record)
                && !matches!(
                    legacy::for_deletion(&path).map_err(incomplete)?,
                    legacy::Record::Ended
                )
            {
                return Err(incomplete(
                    "A legacy application record changed during deletion",
                ));
            }
            fs::remove_file(&path).map_err(|error| {
                let name = path.file_name().unwrap();
                incomplete(format!("Could not remove {name:?}: {error}"))
            })?;
            report.files += 1;
        }
        report.kept = self.kept;
        // Collection is best effort: the conversation itself is already gone.
        report.files +=
            crate::attachments::Pool::new(self.attachment_bucket.join(layout::ATTACHMENTS))
                .collect(&self.attachment_bucket, live_attachments, &self.released)
                .unwrap_or(0);
        Ok(report)
    }
}

impl RetainedCollaboration {
    fn prepare(directory: &Path, document: &Document) -> Result<Option<Self>, String> {
        let directory = directory.to_path_buf();
        let Some(metadata) = crate::disk::metadata_if_present(&directory)
            .map_err(|error| format!("Could not inspect collaborator files: {error}"))?
        else {
            return Ok(None);
        };
        if !crate::disk::ordinary_directory(&metadata) {
            return Err("Collaborator storage is not an owned directory".into());
        }
        // Everything below this directory stays put. In particular, do not
        // descend into historical project copies to decide what to retain.
        if fs::read_dir(&directory)
            .and_then(|mut entries| entries.next().transpose())
            .map_err(|error| format!("Could not inspect collaborator files: {error}"))?
            .is_none()
        {
            return Ok(None);
        }
        // Each receipt contains only the assignments open at that point. Keep
        // the latest known record per stable ID, including closed assignments
        // and historical copies that were never reopened in this session.
        let mut sequence = 0;
        let mut latest = std::collections::BTreeMap::new();
        for event in document
            .events
            .iter()
            .filter(|event| event.get("type").and_then(Value::as_str) == Some("collaboration"))
        {
            sequence = event
                .get("sequence")
                .and_then(Value::as_usize)
                .unwrap_or(sequence);
            for record in event
                .get("records")
                .and_then(Value::as_array)
                .unwrap_or_default()
            {
                if let Some(id) = record.get("id").and_then(Value::as_str) {
                    latest.insert(id, record);
                }
            }
        }
        let records = latest
            .into_values()
            .map(|record| {
                let field = |name| record.get(name).cloned().unwrap_or(Value::Null);
                Value::object([
                    ("id", field("id")),
                    ("number", field("number")),
                    ("title", field("title")),
                    ("state", field("state")),
                    ("child_session", field("child_session")),
                    ("directory", field("directory")),
                    (
                        "closed",
                        record
                            .get("closed")
                            .cloned()
                            .unwrap_or_else(|| field("workspace_closed")),
                    ),
                    ("sent_version", field("sent_version")),
                    ("received_version", field("received_version")),
                    ("files", field("files")),
                    ("reported_files", field("reported_files")),
                    ("checks", field("checks")),
                    ("report", field("report")),
                    ("reviewed", field("reviewed")),
                    ("error", field("error")),
                ])
            })
            .collect();
        let manifest = directory.join(format!("parent-{sequence}.json"));
        let bytes = Value::object([
            ("format", Value::string("jecode.collaboration.retained")),
            ("format_version", Value::number(1)),
            ("parent_session_id", Value::string(&document.id)),
            (
                "working_directory",
                Value::string(document.directory.to_string_lossy()),
            ),
            ("receipt_sequence", Value::number(sequence)),
            ("records", Value::Array(records)),
        ])
        .encode()
        .into_bytes();
        Ok(Some(Self {
            directory,
            manifest,
            bytes,
        }))
    }

    fn save(&self) -> Result<(), String> {
        match crate::disk::metadata_if_present(&self.manifest)
            .map_err(|error| format!("Could not inspect retained collaborator record: {error}"))?
        {
            Some(metadata) => {
                if crate::disk::linked(&metadata) || !metadata.is_file() {
                    return Err("Retained collaborator record is not an ordinary file".into());
                }
                if fs::read(&self.manifest).map_err(|error| error.to_string())? != self.bytes {
                    return Err(
                        "Retained collaborator record changed; session was not deleted".into(),
                    );
                }
            }
            None => crate::disk::atomic_write(&self.manifest, &self.bytes)
                .map_err(|error| format!("Could not retain collaborator record: {error}"))?,
        }
        Ok(())
    }
}

fn incomplete(message: impl AsRef<str>) -> String {
    format!(
        "Session deletion is incomplete: {}. Some owned files may already be gone.",
        message.as_ref()
    )
}

/// The summary cache, its staging files and set-aside damaged journal tails,
/// named as the summary and journal writers name them.
fn sidecar(name: &str) -> bool {
    if name == layout::SUMMARY {
        return true;
    }
    [
        Path::new(layout::JOURNAL).with_extension("jsonl.damaged-"),
        Path::new(layout::SUMMARY).with_extension("tmp-"),
    ]
    .iter()
    .any(|prefix| {
        name.strip_prefix(prefix.to_string_lossy().as_ref())
            .is_some_and(generated_id)
    })
}

/// Every folder from `home` down to `path` that exists is an ordinary
/// directory. The owner creates them, so a replaced one is rejected before
/// any descendant is followed for removal.
pub(crate) fn inspect_owned(home: &Path, path: &Path) -> Result<(), String> {
    let below = path
        .strip_prefix(home)
        .map_err(|_| "Owned session path is outside its home")?;
    let mut current = home.to_path_buf();
    for part in std::iter::once(None).chain(below.components().map(Some)) {
        if let Some(part) = part {
            current.push(part);
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if crate::disk::linked(&metadata) || !metadata.is_dir() => {
                return Err(format!(
                    "Owned directory is not a regular directory: {}",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("Could not inspect owned directory: {error}")),
        }
    }
    Ok(())
}

fn inspect_file(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if crate::disk::linked(&metadata) || !metadata.is_file() => Err(format!(
            "Owned session path is a link or special entry: {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(format!(
            "Session file disappeared during deletion: {}",
            path.display()
        )),
        Err(error) => Err(format!("Could not inspect session file: {error}")),
    }
}

#[cfg(test)]
mod tests;
