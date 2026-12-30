use super::{Document, canonical, layout, same_directory, valid_id};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone)]
pub struct Store {
    home: PathBuf,
    pub(super) directory: PathBuf,
    pub(super) sessions: PathBuf,
    shared_attachments: Option<crate::attachments::Pool>,
}

pub struct Summary {
    pub id: String,
    pub code: String,
    pub title: String,
    pub created: u64,
    pub prompts: usize,
    pub preview: String,
    pub updated: u64,
    pub backend: String,
    pub model: String,
}

impl Summary {
    pub fn label(&self) -> String {
        super::label(&self.code)
    }

    pub fn from_document(document: &Document) -> Self {
        Self {
            id: document.id.clone(),
            code: String::new(),
            title: document.title.clone().unwrap_or_default(),
            created: document.created,
            updated: document.updated,
            preview: document.preview(),
            prompts: document
                .messages
                .iter()
                .filter(|m| m.get("role").and_then(crate::json::Value::as_str) == Some("user"))
                .count(),
            model: document.model_label().into(),
            backend: document.backend.clone(),
        }
    }

    pub fn age(&self) -> String {
        match self.elapsed() {
            now if now == "just now" => now,
            elapsed => format!("{elapsed} ago"),
        }
    }
    /// The compact age: `just now`, `5m`, `2h`, `3d`.
    pub fn elapsed(&self) -> String {
        let age = super::now().saturating_sub(self.updated) / 1000;
        match age {
            0..60 => "just now".into(),
            60..3600 => format!("{}m", age / 60),
            3600..86400 => format!("{}h", age / 3600),
            _ => format!("{}d", age / 86400),
        }
    }
}

#[derive(Default)]
pub struct Listing {
    pub sessions: Vec<Summary>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct Inventory {
    ids: BTreeSet<String>,
    cached: std::collections::BTreeMap<String, Summary>,
    warnings: Vec<String>,
}

pub(super) struct Lease {
    // The lock covers the append journal.
    _lock: SessionLock,
    store: Store,
    id: String,
    journal: Mutex<Option<super::journal::Position>>,
}

pub(super) struct SessionLock(File);

impl SessionLock {
    pub(super) fn acquire(directory: &Path, create: bool) -> Result<Self, String> {
        let path = directory.join(layout::LOCK);
        reject_special(&path)?;
        // Never replace a lock file: another process may hold or wait on it.
        let lock = crate::disk::private_options()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .open(path)
            .map_err(|error| format!("Could not open session lock: {error}"))?;
        lock.try_lock()
            .map_err(|error| format!("Session is already open or cannot be locked: {error}"))?;
        Ok(Self(lock))
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        // A concurrent Unix fork can retain a duplicate until exec closes it.
        // Unlock explicitly so releasing this lease also releases that lock.
        let _ = self.0.unlock();
    }
}

impl Store {
    /// The folder session `id` owns: its journal, lock, summary, attachments,
    /// saved outputs, temporary area and collaborator storage.
    pub(crate) fn session_directory(&self, id: &str) -> PathBuf {
        self.sessions.join(id)
    }

    /// Saved tool outputs of session `id`, which also resolve the outputs of
    /// the collaborators it starts.
    pub fn outputs(
        &self,
        id: &str,
        redactor: crate::redact::Redactor,
    ) -> Result<crate::output::Store, String> {
        Ok(crate::output::Store::for_session(
            self.sessions.clone(),
            self.directory.clone(),
            id,
            redactor,
        )?
        .with_collaborators(self.collaborator_home(id)))
    }

    /// Where session `id` keeps collaborator sessions and retained records.
    pub fn collaboration(&self, id: &str) -> PathBuf {
        self.session_directory(id).join(layout::COLLABORATION)
    }

    /// Where the collaborators of session `id` keep their own sessions.
    pub fn collaborator_home(&self, id: &str) -> PathBuf {
        self.collaboration(id).join(layout::CHILD_HOME)
    }

    /// Shared pools retain the parent's ownership boundary, not the child's home.
    pub fn attachments(&self, id: &str) -> crate::attachments::Pool {
        self.shared_attachments.clone().unwrap_or_else(|| {
            crate::attachments::Pool::for_session(
                self.home(),
                self.session_directory(id).join(layout::ATTACHMENTS),
            )
        })
    }

    pub(crate) fn is_shared_attachments(&self) -> bool {
        self.shared_attachments.is_some()
    }

    pub(crate) fn share_attachments(&mut self, parent: &Store, parent_id: &str) {
        self.shared_attachments = Some(parent.attachments(parent_id));
    }

    /// Where saved session folders live (`<home>/sessions`).
    pub fn sessions_dir(&self) -> &Path {
        &self.sessions
    }

    /// The Jecode home, or a collaborator's own home, holding these sessions.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The canonical project directory these sessions belong to.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn temporary_area(&self, id: &str) -> Result<crate::scratch::Area, String> {
        crate::scratch::Area::new(
            &self.home,
            self.session_directory(id).join(layout::TEMPORARY),
            self.directory.clone(),
            id,
        )
    }

    /// Where a session journal belongs, for measurements of copied journals.
    #[cfg(test)]
    pub fn fixture_journal(&self, id: &str) -> PathBuf {
        self.journal_path(id)
    }

    #[cfg(test)]
    pub fn fixture_load(&self, id: &str) -> Result<Document, String> {
        self.read(id)
    }

    /// A saved document, read without opening its session or changing files.
    pub fn read(&self, id: &str) -> Result<Document, String> {
        self.load(id).map(|(document, _)| document)
    }

    pub fn new(home: PathBuf, directory: &Path) -> Result<Self, String> {
        if !home.is_absolute() {
            return Err("Session configuration directory must be absolute".into());
        }
        let directory = canonical(directory)?;
        let sessions = home.join(layout::SESSIONS);
        Ok(Self {
            home,
            directory,
            sessions,
            shared_attachments: None,
        })
    }

    /// Saved conversations for this working directory. A folder without a
    /// journal, such as a fresh session's temporary area or a deleted one's
    /// retained collaborator files, is not a conversation.
    pub fn list(&self) -> Result<Listing, String> {
        self.list_inner(true, None)
    }

    /// Reads saved conversations without creating or repairing summary caches.
    pub fn list_read_only(&self) -> Result<Listing, String> {
        self.list_inner(false, None)
    }

    /// Use the same journal inventory for code lookup and listing, including
    /// damaged journals, without opening histories just to resolve a code.
    pub(super) fn inventory(&self) -> Result<(BTreeSet<String>, Vec<String>), String> {
        let found = self.inventory_with_summaries()?;
        Ok((found.ids, found.warnings))
    }

    fn inventory_with_summaries(&self) -> Result<Inventory, String> {
        crate::disk::inspect_owned(&self.home, &self.sessions)?;
        let entries = match fs::read_dir(&self.sessions) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Inventory::default());
            }
            Err(error) => return Err(format!("Could not list sessions: {error}")),
        };
        let mut found = Inventory::default();
        for entry in entries {
            let entry = entry.map_err(|error| format!("Could not list sessions: {error}"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if valid_id(&name) {
                let path = entry.path();
                match crate::disk::metadata_if_present(&path) {
                    Ok(Some(metadata)) if crate::disk::ordinary_directory(&metadata) => {
                        match crate::disk::metadata_if_present(&path.join(layout::JOURNAL)) {
                            Ok(Some(_)) => {
                                // In the flat root the journal, not a mutable cache,
                                // determines which project owns a conversation.
                                let header =
                                    super::journal::working_directory(&self.journal_path(&name));
                                if let Ok(Some(dir)) = &header
                                    && !same_directory(dir, &self.directory)
                                {
                                    continue;
                                }
                                if let Some(stamp) = super::summary::stamp(self, &name)
                                    && let Some((dir, summary)) =
                                        super::summary::load_any(self, &name, &stamp)
                                {
                                    if same_directory(&dir, &self.directory) {
                                        found.cached.insert(name.clone(), summary);
                                    } else if !matches!(header, Ok(Some(_))) {
                                        continue;
                                    }
                                }
                                found.ids.insert(name);
                            }
                            Ok(None) => {}
                            Err(error) => found.warnings.push(format!(
                                "Session {name}: Could not inspect session journal: {error}"
                            )),
                        }
                    }
                    Ok(Some(metadata)) if crate::disk::linked(&metadata) => found.warnings.push(
                        format!("Session {name}: session folder is a link; it was left unchanged"),
                    ),
                    Ok(_) => {}
                    Err(error) => found.warnings.push(format!("Session {name}: {error}")),
                }
            }
        }
        Ok(found)
    }

    pub(super) fn list_inner(
        &self,
        cache: bool,
        current: Option<&super::Handle>,
    ) -> Result<Listing, String> {
        let mut found = self.inventory_with_summaries()?;
        let mut listing = Listing {
            sessions: vec![],
            warnings: found.warnings,
        };
        for id in &found.ids {
            if let Some(summary) = found.cached.remove(id) {
                listing.sessions.push(summary);
                continue;
            }
            let stamp = super::summary::stamp(self, id);
            match self.load(id) {
                Ok((document, _)) => {
                    let summary = Summary::from_document(&document);
                    if cache && let Some(stamp) = &stamp {
                        // The cache is optional; opening still validates the journal itself.
                        let _ = super::summary::save(
                            self,
                            &document,
                            &summary.preview,
                            summary.prompts,
                            stamp,
                        );
                    }
                    listing.sessions.push(summary);
                }
                Err(error) => listing.warnings.push(format!("Session {id}: {error}")),
            }
        }
        listing
            .sessions
            .sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        // Keep unreadable journals in the namespace even when adding a live row.
        if let Some(id) = current.and_then(|live| live.include_current(&mut listing.sessions)) {
            found.ids.insert(id);
        }
        super::codes::assign(&found.ids, &mut listing.sessions);
        Ok(listing)
    }

    pub(super) fn acquire(&self, id: &str) -> Result<Lease, String> {
        if !valid_id(id) {
            return Err("Invalid session identifier".into());
        }
        crate::disk::inspect_owned(&self.home, &self.sessions)?;
        let directory = self.session_directory(id);
        crate::disk::ensure_private_directory(&self.sessions)
            .and_then(|_| crate::disk::ensure_private_directory(&directory))
            .map_err(|error| format!("Could not create session directory: {error}"))?;
        Ok(Lease {
            _lock: SessionLock::acquire(&directory, true)?,
            store: self.clone(),
            id: id.into(),
            journal: Mutex::new(None),
        })
    }

    pub(super) fn create(&self, id: &str) -> Result<Lease, String> {
        let lease = self.acquire(id)?;
        if self.journal_path(id).exists() {
            return Err("Session identifier already exists; saved data was left unchanged".into());
        }
        Ok(lease)
    }

    /// The saved document, and whether a damaged journal tail was set aside.
    pub(super) fn load(&self, id: &str) -> Result<(Document, bool), String> {
        let saved = self.load_journal(id)?;
        Ok((saved.document, saved.position.damaged()))
    }

    fn load_journal(&self, id: &str) -> Result<Box<super::journal::Saved>, String> {
        if !valid_id(id) {
            return Err("Invalid session identifier".into());
        }
        crate::disk::inspect_owned(&self.home, &self.sessions)?;
        if let Some(metadata) = crate::disk::metadata_if_present(&self.session_directory(id))
            .map_err(|error| format!("Could not inspect session directory: {error}"))?
            && !crate::disk::ordinary_directory(&metadata)
        {
            return Err(
                "Session folder is a link or not a directory; it was left unchanged".into(),
            );
        }
        let journal = self.journal_path(id);
        if !journal.exists() {
            return Err("Session not found in this working directory".into());
        }
        match super::journal::read(&journal, id, &self.directory)? {
            super::journal::Read::Saved(saved) => Ok(saved),
            super::journal::Read::NoCheckpoint => {
                Err("Session journal contains no complete checkpoint; file left unchanged".into())
            }
        }
    }

    pub(super) fn journal_path(&self, id: &str) -> PathBuf {
        self.session_directory(id).join(layout::JOURNAL)
    }

    pub(super) fn summary_path(&self, id: &str) -> PathBuf {
        self.session_directory(id).join(layout::SUMMARY)
    }
}

impl Lease {
    /// Keep the replay position: recovery can append without rereading history.
    pub(super) fn load(&self) -> Result<(Document, bool), String> {
        let saved = self.store.load_journal(&self.id)?;
        let damaged = saved.position.damaged();
        *self.journal.lock().unwrap() = Some(saved.position);
        Ok((saved.document, damaged))
    }

    /// Saves a whole document, as fixtures and measurements do.
    #[cfg(test)]
    pub fn save(&self, document: &Document) -> Result<(), String> {
        let summary = Summary::from_document(document);
        self.save_tail(
            &super::journal::Tail::whole(document),
            &summary.preview,
            summary.prompts,
        )
    }

    /// The preview and count describe the whole conversation, not just its tail.
    pub fn save_tail(
        &self,
        tail: &super::journal::Tail<'_>,
        preview: &str,
        prompts: usize,
    ) -> Result<(), String> {
        let document = tail.document;
        if document.id != self.id || !same_directory(&document.directory, &self.store.directory) {
            return Err("Session identity or working directory changed".into());
        }
        super::journal::append(
            &self.store.journal_path(&self.id),
            tail,
            &mut self.journal.lock().unwrap(),
        )?;
        if let Some(stamp) = super::summary::stamp(&self.store, &self.id) {
            // A cache failure cannot turn a committed checkpoint into a failed save.
            let _ = super::summary::save(&self.store, document, preview, prompts, &stamp);
        }
        Ok(())
    }

    /// Messages and events already journaled, once the journal was read.
    pub fn history(&self) -> Option<(usize, usize)> {
        self.journal
            .lock()
            .unwrap()
            .as_ref()
            .map(super::journal::Position::history)
    }
}

pub(super) fn reject_special(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || crate::disk::linked(&metadata) => {
            Err("Session files and locks must be regular files, not links".into())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Could not access session file: {error}")),
    }
}

#[cfg(all(test, unix))]
mod lock_tests {
    use super::*;
    use crate::{effort::Effort, test_support::Directory};

    #[test]
    fn dropping_a_lease_releases_the_lock_while_a_duplicated_descriptor_is_open() {
        let home = Directory::new();
        let directory = Directory::new();
        let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
        let doc = Document::new(
            directory.path().to_path_buf(),
            "fixture/model".into(),
            Effort::Default,
        )
        .unwrap();
        let lease = store.acquire(&doc.id).unwrap();
        let duplicate = lease._lock.0.try_clone().unwrap();
        assert!(store.acquire(&doc.id).is_err());
        drop(lease);
        let next = store.acquire(&doc.id).unwrap();
        assert!(store.acquire(&doc.id).is_err());
        drop(duplicate);
        assert!(store.acquire(&doc.id).is_err());
        drop(next);
        assert!(store.acquire(&doc.id).is_ok());
    }
}
