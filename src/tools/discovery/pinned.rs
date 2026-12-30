//! Keep the temporary root pinned throughout discovery. Resolve even metadata
//! relative to a checked directory, never through an old absolute pathname.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Component, Path, PathBuf},
};

pub(in crate::tools) struct Root<'a> {
    root: &'a Path,
    directory: Directory,
    strict_alias: bool,
}

impl<'a> Root<'a> {
    pub(super) fn new(root: &'a Path) -> io::Result<Self> {
        Self::open_root(root, true)
    }

    pub(in crate::tools) fn project(root: &'a Path) -> io::Result<Self> {
        Self::open_root(root, false)
    }

    fn open_root(root: &'a Path, strict_alias: bool) -> io::Result<Self> {
        // The root is canonical. Check each component from the volume root,
        // without following a substituted link.
        let volume = root.ancestors().last().ok_or_else(changed)?;
        let below = root.strip_prefix(volume).map_err(|_| changed())?;
        let directory = Directory::open(volume, below)?;
        Ok(Self {
            root,
            directory,
            strict_alias,
        })
    }

    fn relative<'p>(&self, path: &'p Path) -> io::Result<&'p Path> {
        let relative = path.strip_prefix(self.root).map_err(|_| changed())?;
        for part in relative.components() {
            match part {
                Component::Normal(name)
                    if !self.strict_alias
                        || name.to_str().is_some_and(crate::scratch::alias_name) => {}
                _ => return Err(changed()),
            }
        }
        Ok(relative)
    }

    pub(super) fn read_dir(&self, path: &Path) -> io::Result<fs::ReadDir> {
        let dir = Directory::open(&self.directory.path, self.relative(path)?)?;
        fs::read_dir(&dir.path)
    }

    fn with_entry<T>(
        &self,
        path: &Path,
        open: impl FnOnce(PathBuf) -> io::Result<T>,
    ) -> io::Result<T> {
        let relative = self.relative(path)?;
        let parent = relative.parent().ok_or_else(changed)?;
        let dir = Directory::open(&self.directory.path, parent)?;
        open(dir.path.join(relative.file_name().ok_or_else(changed)?))
    }

    pub(in crate::tools) fn metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        if path == self.root {
            return fs::metadata(&self.directory.path);
        }
        self.with_entry(path, fs::symlink_metadata)
    }

    pub(in crate::tools) fn read_file(&self, path: &Path) -> io::Result<File> {
        let file = self.with_entry(path, |entry| options(false).open(entry))?;
        let meta = file.metadata()?;
        if !meta.is_file() || crate::disk::linked(&meta) {
            return Err(changed());
        }
        Ok(file)
    }
}

fn changed() -> io::Error {
    io::Error::other("Path entry changed before opening")
}

struct Directory {
    path: PathBuf,
    #[cfg(windows)]
    guards: Vec<File>,
    #[cfg(unix)]
    _guard: Option<File>,
}

impl Directory {
    fn open(base: &Path, relative: &Path) -> io::Result<Self> {
        let mut dir = Self {
            path: base.to_path_buf(),
            #[cfg(windows)]
            guards: Vec::new(),
            #[cfg(unix)]
            _guard: None,
        };
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(changed());
            };
            dir.path.push(name);
            let file = options(true).open(&dir.path)?;
            if !crate::disk::ordinary_directory(&file.metadata()?) {
                return Err(changed());
            }
            #[cfg(windows)]
            dir.guards.push(file);
            #[cfg(unix)]
            {
                use std::os::fd::AsRawFd;
                dir.path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
                dir._guard = Some(file);
            }
        }
        Ok(dir)
    }
}

#[cfg(unix)]
fn options(dir: bool) -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    // Linux x64: O_PATH needs traversal, not listing rights on ancestors.
    // O_NONBLOCK prevents waiting on a substituted FIFO.
    const PATH: i32 = 0o10000000;
    const NOFOLLOW: i32 = 0o400000;
    const DIRECTORY: i32 = 0o200000;
    const NONBLOCK: i32 = 0o4000;
    let mut opts = OpenOptions::new();
    opts.read(true)
        .custom_flags(NOFOLLOW | if dir { PATH | DIRECTORY } else { NONBLOCK });
    opts
}

#[cfg(windows)]
fn options(dir: bool) -> OpenOptions {
    use std::os::windows::fs::OpenOptionsExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const TRAVERSE_AND_READ_ATTRIBUTES: u32 = 0x20 | 0x80;
    let mut opts = OpenOptions::new();
    opts.read(true).custom_flags(OPEN_REPARSE_POINT);
    if dir {
        // FILE_SHARE_READ | FILE_SHARE_WRITE, not FILE_SHARE_DELETE: keep
        // checked ancestors in place while opening the next component.
        opts.access_mode(TRAVERSE_AND_READ_ATTRIBUTES)
            .share_mode(3)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS);
    }
    opts
}
