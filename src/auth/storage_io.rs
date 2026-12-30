//! Shared private JSON storage primitives for subscription account stores.

use crate::auth::openai::native;
use crate::cancel::Cancellation;
use crate::json::{self, Value};
use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) enum ReadError {
    Invalid(String),
    Io(String),
}

impl From<ReadError> for String {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Invalid(message) | ReadError::Io(message) => message,
        }
    }
}

pub(crate) fn now() -> Result<u64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "System clock is invalid")?
        .as_secs())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn is_account_record(name: &std::ffi::OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"account-") && name.ends_with(b".json")
}

pub(crate) fn check_path(path: &Path, directory: bool, label: &str) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| format!("Could not inspect {label} path"))?;
    if crate::disk::linked(&metadata) {
        return Err(format!("{label} path contains a link or junction"));
    }
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(format!("{label} path has an unexpected type"));
    }
    Ok(())
}

pub(crate) fn protect_file(path: &Path, label: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|_| format!("Could not protect {label} record"))?;
    }
    #[cfg(windows)]
    {
        let _ = label;
        native::protect(path, false)?;
    }
    Ok(())
}

pub(super) fn ensure_dir(directory: &Path, label: &str) -> Result<(), String> {
    let parent = directory
        .parent()
        .ok_or_else(|| format!("Invalid {label} path"))?;
    if parent.exists() {
        check_path(parent, true, label)?;
    }
    fs::create_dir_all(directory).map_err(|_| format!("Could not create {label} directory"))?;
    check_path(directory, true, label)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| format!("Could not protect {label} directory"))?;
    }
    #[cfg(windows)]
    native::protect(directory, true)?;
    Ok(())
}

pub(super) fn lock_dir(
    directory: &Path,
    label: &str,
    cancel: &Cancellation,
) -> Result<File, String> {
    ensure_dir(directory, label)?;
    let path = directory.join(".lock");
    if crate::disk::metadata_if_present(&path)
        .map_err(|_| format!("Could not inspect {label} lock"))?
        .is_some()
    {
        check_path(&path, false, label)?;
    }
    let file = crate::disk::private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|_| format!("Could not open {label} lock"))?;
    protect_file(&path, label)?;
    loop {
        if cancel.requested() {
            return Err("Operation cancelled".into());
        }
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => cancel.wait(Duration::from_millis(50))?,
            Err(TryLockError::Error(_)) => return Err(format!("Could not lock {label}s")),
        }
    }
}

pub(crate) fn atomic_write(
    directory: &Path,
    path: &Path,
    value: &Value,
    limit: usize,
    label: &str,
) -> Result<(), String> {
    if path.exists() {
        check_path(path, false, label)?;
    }
    let bytes = format!("{}\n", value.encode()).into_bytes();
    if bytes.len() > limit {
        return Err(format!("{label} record exceeds size limit"));
    }
    let random = native::random(12, &Cancellation::default())?;
    let temporary = directory.join(format!(".pending-{}", hex(&random)));
    let mut file = crate::disk::private_options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| format!("Could not create {label} record"))?;
    let outcome = (|| {
        protect_file(&temporary, label)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| format!("Could not write {label} record"))?;
        drop(file);
        fs::rename(&temporary, path).map_err(|_| format!("Could not replace {label} record"))?;
        protect_file(path, label)?;
        crate::disk::sync_directory(directory)
            .map_err(|_| format!("Could not sync {label} directory"))?;
        Ok(())
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    outcome
}

pub(crate) fn read_json(
    path: &Path,
    limit: usize,
    label: &str,
) -> Result<Option<Value>, ReadError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ReadError::Io(format!("Could not inspect {label} record"))),
    };
    if crate::disk::linked(&metadata) {
        return Err(ReadError::Io(format!(
            "{label} path contains a link or junction"
        )));
    }
    if !metadata.is_file() {
        return Err(ReadError::Io(format!(
            "{label} path has an unexpected type"
        )));
    }
    if metadata.len() > limit as u64 {
        return Err(ReadError::Invalid(format!("Invalid {label} record")));
    }
    protect_file(path, label).map_err(ReadError::Io)?;
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| ReadError::Io(format!("Could not read {label} record")))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadError::Io(format!("Could not read {label} record")))?;
    if bytes.len() > limit {
        return Err(ReadError::Invalid(format!(
            "{label} record exceeds size limit"
        )));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| ReadError::Invalid(format!("Invalid {label} record encoding")))?;
    Ok(Some(json::parse(&text).map_err(|_| {
        ReadError::Invalid(format!("Invalid {label} record JSON"))
    })?))
}
