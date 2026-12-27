//! A short Linux spelling for a private session directory. The data and its
//! ownership record stay in session storage; only a link lives under /tmp.
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

// Linux's sun_path holds 108 bytes including the NUL. Leave room for the
// separator and a socket filename or a program's own temporary subdirectory.
pub(super) fn needed(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().len() > 64
}

pub(super) struct Alias {
    parent: PathBuf,
    path: PathBuf,
    target: PathBuf,
    identity: (u64, u64),
}

impl Alias {
    pub(super) fn create(target: &Path) -> io::Result<Self> {
        let base = Path::new("/tmp");
        let metadata = fs::symlink_metadata(base)?;
        let mode = metadata.mode();
        if !metadata.is_dir() || (mode & 0o022 != 0 && mode & 0o1000 == 0) {
            return Err(io::Error::other(
                "The system temporary directory does not protect its entries",
            ));
        }
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        for _ in 0..8 {
            let parent = base.join(format!("jc-{}", crate::storage::identifier()));
            match builder.create(&parent) {
                Ok(()) => {
                    let metadata = fs::symlink_metadata(&parent)?;
                    let alias = Self {
                        path: parent.join("t"),
                        parent,
                        target: target.to_path_buf(),
                        identity: (metadata.dev(), metadata.ino()),
                    };
                    std::os::unix::fs::symlink(target, &alias.path)?;
                    return Ok(alias);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "Could not allocate a short temporary directory alias",
        ))
    }

    fn owns_parent(&self) -> bool {
        fs::symlink_metadata(&self.parent).is_ok_and(|metadata| {
            metadata.is_dir() && (metadata.dev(), metadata.ino()) == self.identity
        })
    }

    pub(super) fn points_at(&self, target: &Path) -> bool {
        self.target == target
            && self.owns_parent()
            && fs::read_link(&self.path).is_ok_and(|destination| destination == target)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Alias {
    fn drop(&mut self) {
        if self.owns_parent() {
            if fs::read_link(&self.path).is_ok_and(|target| target == self.target) {
                let _ = fs::remove_file(&self.path);
            }
            // No recursion: an unexpected entry is not ours to delete.
            let _ = fs::remove_dir(&self.parent);
        }
    }
}
