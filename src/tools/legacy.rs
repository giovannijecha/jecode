//! Stop-only support for application groups still owned by an older Jecode
//! guardian. Never start, adopt or signal by PID. The guardian watches its
//! locked record for a stop request until the entire group exits.
use crate::{disk, tools::processes::Process};
use std::fs::{self, File, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const STOP: &str = "\nstop";
const PREFIX: &str = "persistent-";

/// A live view of one launch record, holding it open for status and stop.
pub(crate) struct Application {
    id: String,
    record: String,
    started: Instant,
    stopping: bool,
    file: File,
}

fn identity(path: &Path) -> Result<String, String> {
    let session = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .filter(|id| crate::sessions::valid_id(id))
        .ok_or("Invalid launch session")?;
    let id = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|name| is_record(name))
        .ok_or("Invalid legacy application record name")?;
    Ok(format!("jecode.launch.v1 {session} {id}\n"))
}

/// Only a stop request needs append access. A read-only lookalike should
/// not block the rest of the session's deletion.
fn open(path: &Path, append: bool) -> Result<File, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || disk::linked(&metadata) {
        return Err("Invalid legacy application record".into());
    }
    fs::OpenOptions::new()
        .read(true)
        .append(append)
        .open(path)
        .map_err(|e| e.to_string())
}

/// Whether a guardian still holds the record, which it does until its whole
/// group has exited.
fn held(file: &File) -> Result<bool, String> {
    match file.try_lock_shared() {
        Ok(()) => file.unlock().map(|()| false).map_err(|e| e.to_string()),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(format!("Could not check legacy application: {e}")),
    }
}

/// Hold the same handle through validation and the stop request.
pub(super) fn live(path: &Path) -> Result<Option<Application>, String> {
    inspect(path.parent().ok_or("Missing session directory")?)?;
    locked_application(path, true)
}

fn locked_application(path: &Path, append: bool) -> Result<Option<Application>, String> {
    let file = open(path, append)?;
    if !held(&file)? {
        return Ok(None);
    }
    Application::parse(path, file).map(Some)
}

pub(crate) enum Record {
    Live(Application),
    Ended,
    Foreign,
}

/// A matching filename alone does not establish ownership. For an inactive
/// record, read only the identity, not a possibly damaged application name.
/// A crash between create_new and the first write can leave an empty record.
pub(crate) fn for_deletion(path: &Path) -> Result<Record, String> {
    let mut file = open(path, false)?;
    // Recheck the lock on the handle we will actually signal. If the guardian
    // exited in between, classify the inactive record as usual.
    if held(&file)?
        && let Some(app) = live(path)?
    {
        return Ok(Record::Live(app));
    }
    let expected = identity(path)?;
    let mut prefix = Vec::new();
    (&mut file)
        .take(expected.len() as u64)
        .read_to_end(&mut prefix)
        .map_err(|e| e.to_string())?;
    if prefix.is_empty() || prefix == expected.as_bytes() {
        Ok(Record::Ended)
    } else {
        Ok(Record::Foreign)
    }
}

fn contents(file: &mut File) -> Result<String, String> {
    let mut data = String::new();
    file.take(1025)
        .read_to_string(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > 1024 {
        return Err("Invalid legacy application record".into());
    }
    Ok(data)
}

impl Application {
    fn parse(path: &Path, mut file: File) -> Result<Self, String> {
        let header = identity(path)?;
        let data = contents(&mut file)?;
        let name = data
            .strip_prefix(&header)
            .ok_or("Legacy application belongs to another session")?;
        let stopping = name.ends_with(STOP);
        let name = name.trim_end_matches(STOP);
        if name.chars().any(char::is_control) || name.chars().count() > 120 {
            return Err("Invalid legacy application record".into());
        }
        let id = path.file_name().unwrap().to_string_lossy().into_owned();
        let millis = id
            .strip_prefix(PREFIX)
            .and_then(|id| id.split('-').next())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or("Invalid launch ID")?;
        let elapsed = Duration::from_millis(crate::sessions::now().saturating_sub(millis));
        let started = Instant::now()
            .checked_sub(elapsed)
            .unwrap_or_else(Instant::now);
        Ok(Self {
            id,
            record: data,
            started,
            stopping,
            file,
        })
    }

    fn active(&self) -> Result<bool, String> {
        held(&self.file)
    }

    pub fn stop(&mut self) -> Result<(), String> {
        if !self.stopping && self.active()? {
            // Deletion can hold this handle across preflight. Re-read the same
            // file before appending, not a possibly replaced directory entry.
            self.file.rewind().map_err(|e| e.to_string())?;
            if contents(&mut self.file)? != self.record {
                return Err("Legacy application record changed before stop".into());
            }
            self.file
                .write_all(STOP.as_bytes())
                .map_err(|e| format!("Could not stop legacy application: {e}"))?;
            self.stopping = true;
        }
        Ok(())
    }

    pub fn process(&self, redactor: &crate::redact::Redactor) -> Process {
        Process {
            id: self.id.clone(),
            command: format!(
                "Legacy · {}",
                redactor.text(self.record.lines().nth(1).unwrap_or_default())
            ),
            status: if self.stopping { "stopping" } else { "running" },
            exit_code: None,
            error: None,
            root: None,
            started: self.started,
            finished: None,
            alerts: None,
            awaited: false,
        }
    }
}

pub(crate) fn is_record(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|id| id.len() <= 80 && crate::sessions::generated_id(id))
}

fn inspect(session: &Path) -> Result<(), String> {
    let home = session.ancestors().nth(3).ok_or("Invalid launch session")?;
    crate::sessions::inspect_owned(home, session)
}

/// Recheck on local inspection: one temporarily unreadable record should
/// neither hide its siblings nor strand its application until the next resume.
pub(super) fn running(session: &Path, redactor: &crate::redact::Redactor) -> Vec<Process> {
    if inspect(session).is_err() {
        return vec![];
    }
    let Ok(entries) = fs::read_dir(session) else {
        return vec![];
    };
    let mut processes: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_record))
        .filter_map(|entry| locked_application(&entry.path(), false).ok().flatten())
        .map(|app| app.process(redactor))
        .collect();
    processes.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    processes
}

pub(crate) fn stop_all(launches: &mut [Application]) -> Result<(), String> {
    for launch in launches.iter_mut() {
        launch.stop()?;
    }
    let start = Instant::now();
    for launch in launches {
        while launch.active()? {
            if start.elapsed() > Duration::from_secs(10) {
                return Err(format!(
                    "Still waiting for {} to stop; session was not deleted",
                    launch.id
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
