//! Open temporary entries without following a link substituted since discovery.
//! Keep the checked directory usable until the child or enumerator is open.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Component, Path, PathBuf},
};

pub(super) fn read_dir(root: &Path, path: &Path) -> io::Result<fs::ReadDir> {
    in_directory(root, path, |dir| fs::read_dir(dir))
}

pub(super) fn read_file(root: &Path, path: &Path) -> io::Result<File> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(changed());
    };
    in_directory(root, parent, |dir| {
        let file = options(false).open(dir.join(name))?;
        let meta = file.metadata()?;
        if !meta.is_file() || crate::disk::linked(&meta) {
            return Err(changed());
        }
        Ok(file)
    })
}

fn changed() -> io::Error {
    io::Error::other("Temporary entry changed before opening")
}

fn in_directory<T>(
    root: &Path,
    path: &Path,
    open: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    let relative = path.strip_prefix(root).map_err(|_| changed())?;
    let mut current = PathBuf::from(root);
    #[cfg(windows)]
    let mut guards = Vec::new();
    #[cfg(unix)]
    let mut guard;
    let mut parts = relative.components();
    loop {
        let file = options(true).open(&current)?;
        if !crate::disk::ordinary_directory(&file.metadata()?) {
            return Err(changed());
        }
        #[cfg(windows)]
        guards.push(file);
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // Resolve the next component from the open directory, not its old name.
            guard = file;
            current = PathBuf::from(format!("/proc/self/fd/{}", guard.as_raw_fd()));
        }
        match parts.next() {
            None => return open(&current),
            Some(Component::Normal(name)) => current.push(name),
            _ => return Err(changed()),
        }
    }
}

#[cfg(unix)]
fn options(dir: bool) -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    // Linux x64: O_NOFOLLOW; never block on a substituted FIFO.
    const NOFOLLOW: i32 = 0o400000;
    const DIRECTORY: i32 = 0o200000;
    const NONBLOCK: i32 = 0o4000;
    let mut opts = OpenOptions::new();
    opts.read(true)
        .custom_flags(NOFOLLOW | if dir { DIRECTORY } else { NONBLOCK });
    opts
}

#[cfg(windows)]
fn options(dir: bool) -> OpenOptions {
    use std::os::windows::fs::OpenOptionsExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let mut opts = OpenOptions::new();
    opts.read(true).custom_flags(OPEN_REPARSE_POINT);
    if dir {
        // FILE_SHARE_READ | FILE_SHARE_WRITE, not FILE_SHARE_DELETE: keep
        // checked ancestors in place while opening the next component.
        opts.share_mode(3)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS);
    }
    opts
}
