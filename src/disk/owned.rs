//! JSON ownership records and removal of session-owned directories.
use crate::json::{self, Value};
use std::fs::{self, Metadata};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub struct Marker {
    pub name: &'static str,
    pub format: &'static str,
    pub label: &'static str,
    pub max_bytes: Option<u64>,
}

impl Marker {
    pub fn identity(self, project: &Path, session: &str) -> Value {
        Value::object([
            ("format", Value::string(self.format)),
            ("format_version", Value::number(1)),
            ("directory", Value::string(project.to_string_lossy())),
            ("session_id", Value::string(session)),
        ])
    }

    pub fn read(self, directory: &Path) -> Result<Value, String> {
        let path = directory.join(self.name);
        let metadata = self.inspect(&path)?;
        if !metadata.is_file() || self.max_bytes.is_some_and(|limit| metadata.len() > limit) {
            return Err(format!(
                "{} ownership record must be a regular{} file",
                self.label,
                if self.max_bytes.is_some() {
                    " small"
                } else {
                    ""
                }
            ));
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("Could not read {} ownership: {error}", self.label))?;
        json::parse(&text).map_err(|_| format!("Invalid {} ownership record", self.label))
    }

    fn inspect(self, path: &Path) -> Result<Metadata, String> {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("Could not inspect {} path: {error}", self.label))?;
        if super::linked(&metadata) {
            return Err(format!(
                "{} ownership record is a link or junction",
                self.label
            ));
        }
        Ok(metadata)
    }
}

/// `boundary` is the outermost ancestor this store owns and must recheck.
/// Output checks every ancestor; temporary areas check their four owned levels.
pub struct Directory {
    path: PathBuf,
    boundary: PathBuf,
    marker: Marker,
    identity: Value,
}

impl Directory {
    pub fn new(path: PathBuf, boundary: PathBuf, marker: Marker, identity: Value) -> Self {
        Self {
            path,
            boundary,
            marker,
            identity,
        }
    }

    /// Establish ownership only after the caller has created its private paths.
    pub fn ensure(&self) -> Result<(), String> {
        self.require_ancestors(&self.path)?;
        let marker = self.path.join(self.marker.name);
        if super::metadata_if_present(&marker)
            .map_err(|error| error.to_string())?
            .is_none()
        {
            if fs::read_dir(&self.path)
                .map_err(|error| error.to_string())?
                .next()
                .is_some()
            {
                return Err(format!(
                    "{} directory has no ownership record; existing files were left unchanged",
                    self.marker.label
                ));
            }
            self.write_marker()?;
        }
        self.validate()
    }

    fn validate(&self) -> Result<(), String> {
        if self.marker.read(&self.path)? != self.identity {
            return Err(format!(
                "{} directory belongs to another folder or session",
                self.marker.label
            ));
        }
        Ok(())
    }

    fn validate_for_removal(&self) -> Result<(), String> {
        self.validate().map_err(|error| {
            format!(
                "{error}. Check {} and retry deletion.",
                self.display(&self.path.join(self.marker.name))
            )
        })
    }

    fn write_marker(&self) -> Result<(), String> {
        let path = self.path.join(self.marker.name);
        let mut file = super::private_options()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                format!(
                    "Could not establish {} ownership: {error}",
                    self.marker.label
                )
            })?;
        let result = file
            .write_all(self.identity.encode().as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(format!(
                "Could not save {} ownership: {error}",
                self.marker.label
            ));
        }
        Ok(())
    }

    fn ancestors_present(&self, path: &Path) -> Result<bool, String> {
        if !path.starts_with(&self.boundary) {
            return Err("Owned path is outside its storage boundary".into());
        }
        let ancestors: Vec<_> = path
            .ancestors()
            .take_while(|parent| Some(*parent) != self.boundary.parent())
            .collect();
        for parent in ancestors.into_iter().rev() {
            let Some(metadata) = super::metadata_if_present(parent).map_err(|error| {
                format!(
                    "Could not inspect {} directory {}: {error}. Check access and retry.",
                    self.marker.label,
                    self.display(parent)
                )
            })?
            else {
                return Ok(false);
            };
            if !super::ordinary_directory(&metadata) {
                return Err(format!(
                    "{} path contains a link, junction or non-directory entry at {}. Restore the original directory and retry.",
                    self.marker.label,
                    self.display(parent)
                ));
            }
        }
        Ok(true)
    }

    fn require_ancestors(&self, path: &Path) -> Result<(), String> {
        if !self.ancestors_present(path)? {
            return Err(format!("{} directory disappeared", self.marker.label));
        }
        Ok(())
    }

    fn inspect_entry(&self, path: &Path, links: Links) -> Result<Entry, String> {
        let blocked = |reason: &str| {
            format!(
                "{} entry {}: {reason}. Check this entry and retry deletion without following any links.",
                self.marker.label,
                self.display(path)
            )
        };
        let metadata = fs::symlink_metadata(path).map_err(|error| blocked(&error.to_string()))?;
        if super::linked(&metadata) {
            if matches!(links, Links::Unlink) {
                #[cfg(unix)]
                return Ok(Entry::FileLink);
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    // read_link only decodes symlinks and junctions. Never resolve
                    // the target or infer link type from the destination.
                    fs::read_link(path).map_err(|error| {
                        blocked(&format!("unsupported or unreadable reparse point: {error}"))
                    })?;
                    return Ok(if metadata.file_attributes() & 0x10 != 0 {
                        // FILE_ATTRIBUTE_DIRECTORY
                        Entry::DirectoryLink
                    } else {
                        Entry::FileLink
                    });
                }
            }
            return Err(blocked("unexpected link or junction"));
        }
        if metadata.is_file() {
            Ok(Entry::File)
        } else if metadata.is_dir() {
            Ok(Entry::Directory)
        } else {
            Err(blocked("special file"))
        }
    }

    /// Inspect the complete tree before removing anything. Contents precede
    /// their directories; the ownership marker and root are always last.
    pub fn prepare_removal(self, links: Links) -> Result<Option<Removal>, String> {
        if !self.ancestors_present(&self.path)? {
            return Ok(None);
        }
        self.validate_for_removal()?;
        let marker = self.path.join(self.marker.name);
        let mut entries = Vec::new();
        let mut pending = vec![(self.path.clone(), false)];
        let mut files = 0;
        let mut directories = 0;
        while let Some((path, visited)) = pending.pop() {
            self.require_ancestors(path.parent().ok_or("Invalid owned path")?)?;
            let kind = self.inspect_entry(&path, links)?;
            if (visited || path == self.path) && kind != Entry::Directory {
                return Err(format!(
                    "Owned directory {} changed during inspection. Check it and retry deletion.",
                    self.display(&path)
                ));
            }
            if kind != Entry::Directory {
                files += 1;
                entries.push((path, kind));
            } else if visited {
                if path == self.path {
                    files += 1;
                    entries.push((marker.clone(), Entry::File));
                }
                directories += 1;
                entries.push((path, kind));
            } else {
                pending.push((path.clone(), true));
                let failed = |error| {
                    format!(
                        "Could not list {}: {error}. Check access and retry deletion.",
                        self.display(&path)
                    )
                };
                let mut marker_found = false;
                for entry in fs::read_dir(&path).map_err(failed)? {
                    let entry = entry.map_err(failed)?.path();
                    if entry == marker {
                        marker_found = true;
                    } else {
                        pending.push((entry, false));
                    }
                }
                // A case-insensitive lookup can validate a differently named file.
                // Never schedule it as both ordinary content and the final marker.
                if path == self.path && !marker_found {
                    return Err(format!(
                        "Expected ownership record {} was not listed. Restore its exact name and retry deletion.",
                        self.display(&marker)
                    ));
                }
            }
        }
        Ok(Some(Removal {
            owner: self,
            entries,
            files,
            directories,
        }))
    }

    /// `path` relative to the folder holding this area (the session), so an
    /// error never reveals the user's home. Debug quoting escapes control
    /// characters a filename could use to drive the terminal.
    fn display(&self, path: &Path) -> String {
        let base = self.path.parent().unwrap_or(&self.path);
        let Ok(relative) = path.strip_prefix(base) else {
            return format!(
                "ancestor {} levels above the session",
                base.strip_prefix(path)
                    .map_or(0, |p| p.components().count())
            );
        };
        if relative.as_os_str().is_empty() {
            return "the session folder".into();
        }
        let relative = relative.to_string_lossy();
        #[cfg(windows)]
        let relative = relative.replace('\\', "/");
        format!("{relative:?}")
    }

    fn restore_marker(&self) -> Result<(), String> {
        self.require_ancestors(&self.path)?;
        self.write_marker()?;
        self.require_ancestors(&self.path)?;
        self.validate()
    }
}

#[derive(Clone, Copy)]
pub enum Links {
    Reject,
    Unlink,
}

#[derive(Clone, Copy, PartialEq)]
enum Entry {
    File,
    Directory,
    FileLink,
    #[cfg(windows)]
    DirectoryLink,
}

pub struct Removal {
    owner: Directory,
    entries: Vec<(PathBuf, Entry)>,
    files: usize,
    directories: usize,
}

#[derive(Debug, Default)]
pub struct Removed {
    pub files: usize,
    pub directories: usize,
}

impl Removal {
    pub fn remove(self) -> Result<Removed, String> {
        let owner = &self.owner;
        for (removed, (path, kind)) in self.entries.iter().enumerate() {
            let result = (|| {
                // Recheck the entire owned ancestry before reading the marker
                // or using a prepared path; a parent may have been replaced.
                owner.require_ancestors(&owner.path)?;
                if path != &owner.path {
                    owner.validate_for_removal()?;
                }
                owner.require_ancestors(path.parent().ok_or("Invalid owned path")?)?;
                let links = match kind {
                    Entry::File | Entry::Directory => Links::Reject,
                    _ => Links::Unlink,
                };
                if owner.inspect_entry(path, links)? != *kind {
                    return Err("Entry changed during removal. Check it and retry deletion.".into());
                }
                let result = match kind {
                    Entry::Directory => fs::remove_dir(path),
                    #[cfg(windows)]
                    Entry::DirectoryLink => fs::remove_dir(path),
                    Entry::File | Entry::FileLink => fs::remove_file(path),
                };
                if let Err(error) = result {
                    if path == &owner.path {
                        return match owner.restore_marker() {
                            Ok(()) => Err(format!(
                                "{error}. {} ownership was restored for a retry",
                                owner.marker.label
                            )),
                            Err(restore_error) => Err(format!(
                                "{error}. Could not restore {} ownership: {restore_error}",
                                owner.marker.label
                            )),
                        };
                    }
                    return Err(match kind {
                        Entry::File | Entry::Directory => error.to_string(),
                        _ => format!(
                            "{error}. Remove only the link, not its target, and retry deletion."
                        ),
                    });
                }
                Ok(())
            })();
            result.map_err(|error| {
                let kind = match kind {
                    Entry::Directory => "directory",
                    Entry::File => "file",
                    _ => "link",
                };
                format!(
                    "{} {kind} removal failed at {} after removing {removed} entries: {error}",
                    owner.marker.label,
                    owner.display(path)
                )
            })?;
        }
        Ok(Removed {
            files: self.files,
            directories: self.directories,
        })
    }
}
