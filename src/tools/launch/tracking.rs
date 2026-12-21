//! A persistent launch belongs to the saved session, not a particular Jecode
//! runtime. Its native guardian holds a lock until the entire group exits.
//! Appending a stop request signals only that guardian, never a recorded PID.
use crate::{disk, json::Value, tools::processes::Process};
use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const STOP: &str = "\nstop";
const PREFIX: &str = "persistent-";

pub(crate) struct Launch {
    pub id: String,
    command: String,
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
        .ok_or("Invalid launch name")?;
    Ok(format!("jecode.launch.v1 {session} {id}\n"))
}

pub(crate) fn record(temporary: &Path, program: &std::ffi::OsStr) -> Result<PathBuf, String> {
    let session = temporary.parent().ok_or("Missing launch session")?;
    let id = format!("{PREFIX}{}", crate::sessions::identifier());
    let path = session.join(id);
    let name = Path::new(program)
        .file_name()
        .unwrap_or(program)
        .to_string_lossy();
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    let data = format!("{}{name}", identity(&path)?);
    let mut file = disk::private_options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Could not register persistent launch: {e}; nothing was launched"))?;
    if let Err(e) = file
        .write_all(data.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&path);
        return Err(format!(
            "Could not save persistent launch: {e}; nothing was launched"
        ));
    }
    Ok(path)
}

impl Launch {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let header = identity(path)?;
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || disk::linked(&metadata) || metadata.len() > 1024 {
            return Err("Invalid persistent launch record".into());
        }
        let mut file = fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        let mut data = String::new();
        (&mut file)
            .take(1025)
            .read_to_string(&mut data)
            .map_err(|e| e.to_string())?;
        let name = data
            .strip_prefix(&header)
            .ok_or("Persistent launch belongs to another session")?;
        let stopping = name.ends_with(STOP);
        let name = name.trim_end_matches(STOP);
        if name.chars().any(char::is_control) || name.chars().count() > 120 {
            return Err("Invalid persistent launch record".into());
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
            command: format!("Persistent · {name}"),
            started,
            stopping,
            file,
        })
    }

    pub fn active(&self) -> Result<bool, String> {
        match self.file.try_lock_shared() {
            Ok(()) => self
                .file
                .unlock()
                .map(|()| false)
                .map_err(|e| e.to_string()),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(format!("Could not check persistent launch: {e}")),
        }
    }

    pub fn stop(&mut self) -> Result<(), String> {
        if !self.stopping && self.active()? {
            self.file
                .write_all(STOP.as_bytes())
                .map_err(|e| format!("Could not stop persistent launch: {e}"))?;
            self.stopping = true;
        }
        Ok(())
    }

    pub fn process(&self, redactor: &crate::redact::Redactor) -> Process {
        Process {
            id: self.id.clone(),
            command: redactor.text(&self.command),
            status: if self.stopping { "stopping" } else { "running" },
            exit_code: None,
            error: None,
            root: None,
            started: self.started,
            finished: None,
            awaited: false,
        }
    }

    pub fn control(
        &mut self,
        action: &str,
        redactor: &crate::redact::Redactor,
    ) -> Result<Value, String> {
        if !self.active()? {
            return Ok(Value::object([
                ("process_id", Value::string(&self.id)),
                ("persistent", Value::Bool(true)),
                ("status", Value::string("exited")),
            ]));
        }
        match action {
            "stop" => self.stop()?,
            "poll" => (),
            _ => return Err("Persistent processes have no terminal".into()),
        }
        Ok(self.status(redactor))
    }

    pub fn status(&self, redactor: &crate::redact::Redactor) -> Value {
        let process = self.process(redactor);
        Value::object([
            ("process_id", Value::string(&self.id)),
            ("command", Value::string(process.command)),
            ("persistent", Value::Bool(true)),
            ("status", Value::string(process.status)),
            (
                "elapsed_seconds",
                Value::number(self.started.elapsed().as_secs()),
            ),
        ])
    }
}

pub(crate) fn is_record(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(crate::sessions::valid_id)
}

fn inspect(session: &Path) -> Result<(), String> {
    let home = session.ancestors().nth(3).ok_or("Invalid launch session")?;
    crate::sessions::inspect_owned(home, session)
}

pub(crate) fn lookup(session: Option<&Path>, id: &str) -> Result<Launch, String> {
    let session = session
        .filter(|_| is_record(id))
        .ok_or("Invalid launch session")?;
    inspect(session)?;
    let path = session.join(id);
    if disk::metadata_if_present(&path)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err("No persistent process with that ID in this session".into());
    }
    Launch::open(&path)
}

pub(crate) fn running(session: Option<&Path>) -> Result<Vec<Launch>, String> {
    let Some(session) = session else {
        return Ok(Vec::new());
    };
    inspect(session)?;
    let entries = match fs::read_dir(session) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut launches = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if is_record(&entry.file_name().to_string_lossy()) {
            let launch = Launch::open(&entry.path())?;
            if launch.active()? {
                launches.push(launch);
            }
        }
    }
    launches.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(launches)
}

pub(crate) fn stop_all(launches: &mut [Launch]) -> Result<(), String> {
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
