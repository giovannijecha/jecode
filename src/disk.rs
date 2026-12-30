//! File system helpers shared by Jecode's private stores.
use std::fs::{self, Metadata, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub mod hash;
pub mod lock;
pub mod owned;

pub fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

/// A fresh hidden name beside `path` for staging its replacement. One
/// process-wide counter keeps concurrent writers in a directory apart.
pub fn temporary_beside(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        ".jecode-{}-{}.tmp",
        std::process::id(),
        NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Options for files only the current user may read: mode 0600 on Unix.
pub fn private_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Create a missing directory only the current user may enter: mode 0700 on
/// Unix. An existing directory keeps its permissions.
pub fn private_directory(path: &Path) -> std::io::Result<()> {
    if !path.is_dir() {
        fs::create_dir_all(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// A symbolic link or, on Windows, any reparse point such as a junction.
pub fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Inspect an entry without following links, distinguishing absence from an
/// inspection failure. Callers decide whether links are rejected or skipped.
pub fn metadata_if_present(path: &Path) -> std::io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Open an existing ordinary file for reading without following links or
/// blocking on a special file such as a Unix FIFO.
pub(crate) fn open_regular_read(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Linux x64: O_NOFOLLOW | O_NONBLOCK.
        const NOFOLLOW: i32 = 0o400000;
        const NONBLOCK: i32 = 0o4000;
        options.custom_flags(NOFOLLOW | NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || linked(&metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Path is a link or non-regular file",
        ));
    }
    Ok(file)
}

pub fn ordinary_directory(metadata: &Metadata) -> bool {
    metadata.is_dir() && !linked(metadata)
}

/// Create a private directory if absent, refusing links and checking the result.
/// Returns whether it was created so durable stores can sync its parent.
pub fn ensure_private_directory(path: &Path) -> std::io::Result<bool> {
    let existing = metadata_if_present(path)?;
    if let Some(metadata) = existing {
        if ordinary_directory(&metadata) {
            return Ok(false);
        }
    } else {
        private_directory(path)?;
        if ordinary_directory(&fs::symlink_metadata(path)?) {
            return Ok(true);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "Path is a link, junction or non-directory entry",
    ))
}

/// Replace a private file with a synced staging file in the same directory.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    atomic_write_with(path, |file| file.write_all(bytes))
}

/// Durable stores also sync the directory, which can fail after replacement.
pub fn atomic_write_with(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    replace_file(path, write)?;
    sync_directory(path.parent().unwrap_or(Path::new(".")))
}

/// Sync the staged file and commit by rename. An error leaves the target unchanged.
pub fn replace_file(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    private_directory(path.parent().unwrap_or(Path::new(".")))?;
    let temporary = temporary_beside(path);
    let mut file = private_options()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Windows does not expose directory flushing through the standard library.
pub fn sync_directory(_path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(_path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        Ok(())
    }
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
            Ok(metadata) if linked(&metadata) || !metadata.is_dir() => {
                return Err(format!(
                    "Owned directory is not a regular directory: {}",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("Could not inspect owned directory: {error}")),
        }
    }
    Ok(())
}
