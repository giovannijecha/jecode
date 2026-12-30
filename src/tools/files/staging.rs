//! Same-directory staging shared by both write and edit.
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::StagedFile;

#[cfg(not(windows))]
pub(super) use portable::StagedFile;

#[cfg(not(windows))]
mod portable {
    use std::{
        fs::{self, File, OpenOptions},
        io::{self, Write},
        path::{Path, PathBuf},
    };

    pub(in crate::tools::files) struct StagedFile {
        file: File,
        path: Temporary,
        target: PathBuf,
    }

    struct Temporary(Option<PathBuf>);

    impl Drop for Temporary {
        fn drop(&mut self) {
            if let Some(path) = &self.0 {
                let _ = fs::remove_file(path);
            }
        }
    }

    impl StagedFile {
        pub(in crate::tools::files) fn create(
            path: &Path,
            existing: bool,
            _len: u64,
        ) -> io::Result<Self> {
            let target = path.to_path_buf();
            let path = crate::disk::temporary_beside(path);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if existing {
                use std::os::unix::fs::OpenOptionsExt;
                // Keep staged edits of existing files private until final
                // permissions are applied.
                options.mode(0o600);
            }
            let file = options.open(&path)?;
            Ok(Self {
                file,
                path: Temporary(Some(path)),
                target,
            })
        }

        pub(in crate::tools::files) fn set_permissions(
            &self,
            permissions: fs::Permissions,
        ) -> io::Result<()> {
            self.file.set_permissions(permissions)
        }

        pub(in crate::tools::files) fn sync_all(&mut self) -> io::Result<()> {
            self.file.sync_all()
        }

        pub(in crate::tools::files) fn commit(self) -> io::Result<()> {
            let Self {
                file,
                path: mut stage,
                target,
            } = self;
            drop(file);
            fs::rename(stage.0.as_ref().unwrap(), target)?;
            stage.0 = None;
            Ok(())
        }
    }

    impl Write for StagedFile {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.file.write(data)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }
}
