use crate::redact::{BytePatterns, Redactor};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

mod ownership;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;

pub(crate) use ownership::{Removal, prepare_removal};

#[derive(Clone)]
pub struct Store {
    /// For a session's store, the folder holding its project's session
    /// folders, each with its own `outputs`; otherwise the output directory.
    root: PathBuf,
    redactor: Arc<Mutex<Redactor>>,
    owner: Option<ownership::Identity>,
    establishment: Arc<Mutex<()>>,
    /// The agents above this one in its conversation, nearest first: a
    /// collaborator reads the outputs its main agent hands it.
    ancestors: Vec<(PathBuf, ownership::Identity)>,
    /// Where the collaborators this conversation starts keep their sessions:
    /// the main agent reads the outputs they report.
    collaborators: Option<PathBuf>,
}

pub struct Logs {
    pub stdout: Spool,
    pub stderr: Spool,
    pub stdout_ref: String,
    pub stderr_ref: String,
}

type Observe = Box<dyn FnMut(&[u8], bool, usize) + Send>;

struct OutputListener {
    generation: Arc<AtomicUsize>,
    observe: Observe,
}

pub struct Spool {
    listener: Option<OutputListener>,
    file: File,
    redactor: Arc<Mutex<Redactor>>,
    pending: Vec<u8>,
    published: usize,
    // UTF-16LE matches start at an even byte of the stream, not the chunk.
    odd_start: bool,
    cached: Option<(u64, BytePatterns)>,
}

impl Store {
    pub fn new(root: PathBuf, redactor: Redactor) -> Self {
        Self {
            root,
            redactor: Arc::new(Mutex::new(redactor)),
            owner: None,
            establishment: Arc::new(Mutex::new(())),
            ancestors: Vec::new(),
            collaborators: None,
        }
    }

    /// The outputs of `session`, saved in its folder among `sessions`.
    pub fn for_session(
        sessions: PathBuf,
        project: PathBuf,
        session: &str,
        redactor: Redactor,
    ) -> Result<Self, String> {
        if !sessions.is_absolute() {
            return Err("Output directory must be absolute".into());
        }
        Ok(Self {
            root: sessions,
            redactor: Arc::new(Mutex::new(redactor)),
            owner: Some(ownership::Identity::new(project, session)?),
            establishment: Arc::new(Mutex::new(())),
            ancestors: Vec::new(),
            collaborators: None,
        })
    }

    /// Also resolves the outputs of collaborators whose sessions live in `home`.
    pub fn with_collaborators(mut self, home: PathBuf) -> Self {
        self.collaborators = Some(home);
        self
    }

    /// Lets a collaborator read the outputs of the agents that delegated to it.
    pub fn inherit(&mut self, parent: &Store) {
        if let Some(owner) = &parent.owner {
            self.ancestors = std::iter::once((parent.root.clone(), owner.clone()))
                .chain(parent.ancestors.iter().cloned())
                .collect();
        }
    }
    pub fn include(&mut self, redactor: Redactor) {
        self.redactor.lock().unwrap().include(redactor);
    }

    pub fn redactor(&self) -> Redactor {
        self.redactor.lock().unwrap().clone()
    }

    fn owned_directory(&self) -> Result<PathBuf, String> {
        let _establishment = self.establishment.lock().unwrap_or_else(|e| e.into_inner());
        Ok(if let Some(owner) = &self.owner {
            ownership::ensure(&self.root, owner)?
        } else {
            crate::disk::private_directory(&self.root)
                .map_err(|error| format!("Could not create tool output directory: {error}"))?;
            self.root.clone()
        })
    }

    pub fn create(&self) -> Result<Logs, String> {
        let directory = self.owned_directory()?;
        let id = crate::storage::identifier();
        let make = |stream: &str| {
            let file = crate::disk::private_options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(directory.join(format!("{id}.{stream}")))
                .map_err(|error| format!("Could not save tool output: {error}"))?;
            Ok::<_, String>(Spool {
                listener: None,
                file,
                redactor: self.redactor.clone(),
                pending: vec![],
                published: 0,
                odd_start: false,
                cached: None,
            })
        };
        Ok(Logs {
            stdout: make("stdout")?,
            stderr: make("stderr")?,
            stdout_ref: self.reference(&id, "stdout"),
            stderr_ref: self.reference(&id, "stderr"),
        })
    }

    fn reference(&self, id: &str, stream: &str) -> String {
        match &self.owner {
            Some(owner) => format!("output:{}:{id}:{stream}", owner.session),
            None => format!("output:{id}:{stream}"),
        }
    }

    /// The saved file a reference names. References resolve within one
    /// conversation tree: this store's sessions, the agents above it and the
    /// collaborators it starts; never another conversation's collaborators.
    pub fn resolve(&self, reference: &str) -> Result<PathBuf, String> {
        let (session, id, stream) = parse(reference)
            .ok_or("Invalid output reference: pass the exact output: value a tool returned")?;
        let unavailable = || {
            format!(
                "{reference} is not saved for this conversation or its agents; ask the agent that ran it for the content, or run the command again"
            )
        };
        let directory = match session {
            // Only a store without a session saves unscoped references.
            None if self.owner.is_none() => ownership::flat_directory(&self.root)?,
            None => return Err(unavailable()),
            Some(session) => self.session_directory(session)?.ok_or_else(unavailable)?,
        };
        ownership::saved_file(&directory, id, stream)?.ok_or_else(|| {
            format!(
                "{reference} is no longer saved; run the command again if its output is still needed"
            )
        })
    }

    fn session_directory(&self, session: &str) -> Result<Option<PathBuf>, String> {
        if let Some((root, owner)) = self
            .ancestors
            .iter()
            .find(|(_, owner)| owner.session == session)
        {
            return ownership::owned_directory(root, owner);
        }
        if let Some(directory) =
            ownership::session_directory(&self.root, self.owner.as_ref(), session)?
        {
            return Ok(Some(directory));
        }
        match &self.collaborators {
            Some(home) => ownership::collaborator_directory(home, session),
            None => Ok(None),
        }
    }
}

/// The optional session, the output id and the stream a reference names.
fn parse(reference: &str) -> Option<(Option<&str>, &str, &str)> {
    let parts: Vec<_> = reference.strip_prefix("output:")?.split(':').collect();
    let (session, id, stream) = match parts.as_slice() {
        [id, stream] => (None, *id, *stream),
        [session, id, stream] => (Some(*session), *id, *stream),
        _ => return None,
    };
    (crate::storage::valid_id(id)
        && matches!(stream, "stdout" | "stderr")
        && session.is_none_or(crate::storage::valid_id))
    .then_some((session, id, stream))
}

impl Spool {
    #[cfg(test)]
    pub fn read_only_fixture(path: &std::path::Path) -> Self {
        Self {
            listener: None,
            file: File::open(path).unwrap(),
            redactor: Arc::new(Mutex::new(Redactor::empty())),
            pending: vec![],
            published: 0,
            odd_start: false,
            cached: None,
        }
    }

    /// Observe only masked, written bytes. The flag reports whether the
    /// redactor is withholding a possible secret, never the fragment itself.
    pub fn on_output(
        &mut self,
        generation: Arc<AtomicUsize>,
        observe: impl FnMut(&[u8], bool, usize) + Send + 'static,
    ) {
        self.listener = Some(OutputListener {
            generation,
            observe: Box::new(observe),
        });
    }

    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.pending.extend_from_slice(bytes);
        self.append(false)
    }

    pub fn finish(&mut self) -> std::io::Result<()> {
        self.append(true)?;
        self.file.sync_all()
    }

    fn append(&mut self, finish: bool) -> std::io::Result<()> {
        // Sample before publication. Do not hold a monitor lock across file I/O.
        let generation = self
            .listener
            .as_ref()
            .map(|l| l.generation.load(Ordering::Acquire));
        let revision = crate::redact::revision();
        let renewed = match &self.cached {
            Some((cached_revision, _)) if *cached_revision == revision => false,
            previous => {
                let previous_count = previous.as_ref().map(|(_, patterns)| patterns.count());
                // Release the store lock before scanning: other processes and the
                // opposite stream can continue capturing output independently.
                let patterns = self.redactor.lock().unwrap().output_byte_patterns();
                let changed = previous_count.is_some_and(|count| count != patterns.count());
                self.cached = Some((revision, patterns));
                changed
            }
        };
        let patterns = &self.cached.as_ref().unwrap().1;
        // Secrets are only ever added. On a new registration a previously safe
        // suffix may now begin a credential. Recheck just that boundary once.
        if renewed {
            let end = self.file.stream_position()?;
            let overlap = end.min(patterns.overlap() as u64) as usize;
            self.file.seek(SeekFrom::Start(end - overlap as u64))?;
            let mut context = vec![0; overlap];
            self.file.read_exact(&mut context)?;
            context.extend_from_slice(&self.pending[self.published..]);
            self.pending = context;
            self.published = overlap;
            self.odd_start = !(end - overlap as u64).is_multiple_of(2);
        }
        let (consumed, rewind, redacted) =
            patterns.prefix_with_rewind(&self.pending, finish, self.published, self.odd_start);
        if rewind > 0 {
            let end = self.file.stream_position()?;
            let start = end.saturating_sub(rewind as u64);
            self.file.seek(SeekFrom::Start(start))?;
            self.file.write_all(&redacted)?;
            let new_end = self.file.stream_position()?;
            if new_end < end {
                self.file.set_len(new_end)?;
            }
        } else {
            self.file.write_all(&redacted)?;
        }
        if let (Some(listener), Some(generation)) = (&mut self.listener, generation) {
            (listener.observe)(&redacted, consumed < self.pending.len(), generation);
        }
        self.pending.drain(..consumed);
        self.published = self.published.saturating_sub(consumed);
        self.odd_start ^= !consumed.is_multiple_of(2);
        Ok(())
    }
}

pub fn is_reference(path: &str) -> bool {
    path.starts_with("output:")
}
