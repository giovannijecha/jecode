use super::{boolean, pinned, string};
use crate::{
    cancel::Cancellation,
    json::Value,
    path_filter::{Ignore, Pattern},
};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
};

pub(super) const ERROR_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub(crate) struct Skipped {
    pub hidden: usize,
    pub ignored: usize,
    pub links: usize,
    pub binary: usize,
    pub non_utf8: usize,
    pub other: usize,
}

impl Skipped {
    pub fn value(&self) -> Value {
        let counts = [
            ("hidden", self.hidden),
            ("ignored", self.ignored),
            ("links", self.links),
            ("binary", self.binary),
            ("non_utf8", self.non_utf8),
            ("other", self.other),
        ];
        Value::entries(
            counts
                .into_iter()
                .filter(|(_, count)| *count != 0)
                .map(|(key, count)| (key, Value::number(count))),
        )
    }
}

pub(crate) struct Entry {
    pub absolute: PathBuf,
    pub relative: String,
    pub kind: &'static str,
    pub depth: usize,
    pub size: u64,
}

struct Pending {
    absolute: PathBuf,
    depth: usize,
    explicit: bool,
}

struct ListedDirectory {
    absolute: PathBuf,
    relative: String,
    depth: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Project,
    Outside,
    Temporary,
    TemporaryFile(&'a str),
    Output(&'a str),
}

impl Source<'_> {
    fn label(self, root: &Path, path: &Path) -> Result<String, String> {
        match self {
            Self::TemporaryFile(reference) | Self::Output(reference) => Ok(reference.to_owned()),
            _ => relative(root, path),
        }
    }
}

pub(crate) struct Walk<'a> {
    root: &'a Path,
    pinned: Option<pinned::Root<'a>>,
    cancellation: &'a Cancellation,
    pending: Vec<Pending>,
    listed_directories: Option<VecDeque<ListedDirectory>>,
    ignore: Option<Ignore>,
    pattern: Option<Pattern>,
    /// Each glob, and whether a trailing `/` limits it to directories.
    exclusions: Vec<(Pattern, bool)>,
    include_hidden: bool,
    include_ignored: bool,
    recursive: bool,
    source: Source<'a>,
    pub scope: String,
    pub skipped: Skipped,
    pub errors: Vec<Value>,
    pub errors_count: usize,
    error_bytes: usize,
}

impl<'a> Walk<'a> {
    pub fn new(
        root: &'a Path,
        arguments: &Value,
        recursive: bool,
        file_allowed: bool,
        cancellation: &'a Cancellation,
    ) -> Result<Self, String> {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        let requested = string(arguments, "path", ".")?;
        if requested.is_empty() {
            return Err("path must not be empty".into());
        }
        let absolute = super::super::files::existing_path(root, requested)?;
        let metadata = fs::metadata(&absolute).map_err(|error| error.to_string())?;
        if !(metadata.is_dir() || file_allowed && metadata.is_file()) {
            return Err(if file_allowed {
                "path must refer to a regular file or directory"
            } else {
                "list path must refer to a directory"
            }
            .into());
        }
        Self::start(
            root,
            absolute,
            Source::Project,
            arguments,
            recursive,
            cancellation,
        )
    }

    pub(super) fn start(
        root: &'a Path,
        absolute: PathBuf,
        source: Source<'a>,
        arguments: &Value,
        recursive: bool,
        cancellation: &'a Cancellation,
    ) -> Result<Self, String> {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        if arguments.get("pattern").is_some() {
            match source {
                Source::Output(_) => return Err("pattern selects project paths; it does not apply to an output reference, which is searched as one stream".into()),
                Source::TemporaryFile(_) => return Err("pattern selects project paths or temporary directory entries, not a single temporary file".into()),
                _ => {}
            }
        }
        let scope = source.label(root, &absolute)?;
        let pattern = arguments
            .get("pattern")
            .map(|value| glob(value.as_str(), "pattern must be a nonempty path glob"))
            .transpose()?;
        let mut walk = Self {
            root,
            pinned: match source {
                Source::Temporary | Source::TemporaryFile(_) => Some(pinned::Root::new(root)),
                Source::Project => Some(pinned::Root::project(root)),
                Source::Outside | Source::Output(_) => None,
            }
            .transpose()
            .map_err(|error| error.to_string())?,
            cancellation,
            pending: vec![Pending {
                absolute,
                depth: 0,
                explicit: true,
            }],
            listed_directories: None,
            ignore: matches!(source, Source::Project | Source::Outside).then(|| Ignore::new(root)),
            pattern,
            exclusions: Vec::new(),
            include_hidden: boolean(arguments, "include_hidden", false)?,
            include_ignored: boolean(arguments, "include_ignored", false)?,
            recursive,
            source,
            scope,
            skipped: Skipped::default(),
            errors: Vec::new(),
            errors_count: 0,
            error_bytes: 0,
        };
        if matches!(source, Source::Temporary) {
            walk.scope = walk.result_path(&walk.scope);
        }
        Ok(walk)
    }

    /// Defer opening each directory until the entries at its depth have been offered.
    pub(super) fn shallower_first(mut self) -> Self {
        if self.recursive {
            self.listed_directories = Some(VecDeque::new());
        }
        self
    }

    pub(super) fn with_exclusions(mut self, arguments: &Value) -> Result<Self, String> {
        if let Some(value) = arguments.get("exclude") {
            let error = "exclude must be an array of nonempty path globs";
            self.exclusions = value
                .as_array()
                .ok_or(error)?
                .iter()
                .map(|entry| exclusion(entry, error))
                .collect::<Result<_, _>>()?;
        }
        Ok(self)
    }

    fn excluded(&self, path: &str, directory_only: bool) -> Result<bool, String> {
        for (pattern, only_directories) in &self.exclusions {
            if *only_directories == directory_only && pattern.matches(path, self.cancellation)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Keep glob and ignore matching relative to the walk root. Only the
    // returned paths need to round-trip from the original working directory.
    pub(super) fn with_absolute_results(mut self, outside: bool) -> Self {
        if outside {
            self.source = Source::Outside;
            self.scope = self.result_path(&self.scope);
        }
        self
    }

    pub(super) fn result_path(&self, relative: &str) -> String {
        match self.source {
            Source::Outside => crate::disk::plain(&self.root.join(relative)),
            Source::Temporary if relative == "." => "tmp:".into(),
            Source::Temporary => format!("tmp:{relative}"),
            _ => relative.to_owned(),
        }
    }

    pub(super) fn named_file(&self) -> bool {
        matches!(self.source, Source::TemporaryFile(_) | Source::Output(_))
    }

    pub(super) fn open_file(&self, path: &Path) -> std::io::Result<fs::File> {
        if let Some(root) = &self.pinned {
            root.read_file(path)
        } else {
            fs::File::open(path)
        }
    }

    fn metadata(&self, path: &Path) -> Result<fs::Metadata, String> {
        match &self.pinned {
            Some(root) => root.metadata(path),
            None => fs::symlink_metadata(path),
        }
        .map_err(|error| error.to_string())
    }

    pub fn selected(&self, entry: &Entry) -> Result<bool, String> {
        match &self.pattern {
            Some(pattern) => pattern.matches(&entry.relative, self.cancellation),
            None => Ok(true),
        }
    }

    pub fn error(&mut self, path: &str, error: impl ToString) {
        self.errors_count += 1;
        let error = Value::object([
            ("path", Value::string(self.result_path(path))),
            ("error", Value::string(error.to_string())),
        ]);
        let size = error.encode().len();
        if self.error_bytes + size <= ERROR_BYTES {
            self.error_bytes += size;
            self.errors.push(error);
        }
    }

    pub fn next(&mut self) -> Result<Option<Entry>, String> {
        loop {
            if self.cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            let Some(pending) = self.pending.pop() else {
                if !self.descend_next_listed_directory() {
                    return Ok(None);
                }
                continue;
            };
            let path = match self.source.label(self.root, &pending.absolute) {
                Ok(path) => path,
                Err(error) => {
                    self.skipped.non_utf8 += 1;
                    let label = if matches!(self.source, Source::Temporary) {
                        pending
                            .absolute
                            .strip_prefix(self.root)
                            .unwrap_or(Path::new("."))
                    } else {
                        &pending.absolute
                    };
                    self.error(&label.to_string_lossy(), error);
                    continue;
                }
            };
            let name = pending
                .absolute
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !pending.explicit
                && matches!(self.source, Source::Temporary)
                && !crate::scratch::alias_name(name)
            {
                if !crate::scratch::reserved_name(name) {
                    self.skipped.other += 1;
                }
                continue;
            }
            if !pending.explicit && self.excluded(&path, false)? {
                continue;
            }
            let metadata = match self.metadata(&pending.absolute) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.error(&path, error);
                    continue;
                }
            };
            // Project walks allow cloud placeholders. Temporary storage rejects
            // all reparse points, not just Windows name surrogates.
            let linked = match self.source {
                Source::Temporary | Source::TemporaryFile(_) => crate::disk::linked(&metadata),
                _ => metadata.file_type().is_symlink(),
            };
            let directory = metadata.is_dir() && !linked;
            if pending.explicit {
                let error = match self.source {
                    Source::Temporary if !directory => {
                        Some("Temporary path must refer to a directory")
                    }
                    Source::TemporaryFile(_) if linked || !metadata.is_file() => {
                        Some("Temporary path must refer to a regular file")
                    }
                    Source::Output(_) if linked || !metadata.is_file() => {
                        Some("Saved output reference no longer names a regular file")
                    }
                    _ => None,
                };
                if let Some(error) = error {
                    self.error(&path, error);
                    continue;
                }
            }
            if directory && !pending.explicit && self.excluded(&path, true)? {
                continue;
            }
            if !pending.explicit {
                if !self.include_hidden && name.starts_with('.') {
                    self.skipped.hidden += 1;
                    continue;
                }
                if !self.include_ignored
                    && (name == ".git"
                        || self
                            .ignore
                            .as_mut()
                            .is_some_and(|ignore| ignore.ignored_entry(&path, directory)))
                {
                    self.skipped.ignored += 1;
                    continue;
                }
            }
            if directory && (pending.explicit || self.recursive) {
                if !pending.explicit
                    && let Some(directories) = &mut self.listed_directories
                {
                    directories.push_back(ListedDirectory {
                        absolute: pending.absolute.clone(),
                        relative: path.clone(),
                        depth: pending.depth,
                    });
                } else {
                    self.descend(&pending.absolute, &path, pending.depth);
                }
            }
            if pending.explicit && directory {
                continue;
            }
            return Ok(Some(Entry {
                absolute: pending.absolute,
                relative: path,
                kind: if linked {
                    "symlink"
                } else if directory {
                    "directory"
                } else if metadata.is_file() {
                    "file"
                } else {
                    "other"
                },
                depth: pending.depth,
                size: metadata.len(),
            }));
        }
    }

    fn descend_next_listed_directory(&mut self) -> bool {
        let Some(directory) = self
            .listed_directories
            .as_mut()
            .and_then(VecDeque::pop_front)
        else {
            return false;
        };
        // A queued directory can become a link before its page is built.
        let unchanged = if self.pinned.is_some() {
            self.metadata(&directory.absolute)
                .map(|metadata| crate::disk::ordinary_directory(&metadata))
        } else {
            fs::canonicalize(&directory.absolute)
                .map(|resolved| resolved == directory.absolute)
                .map_err(|error| error.to_string())
        };
        match unchanged {
            Ok(true) => self.descend(&directory.absolute, &directory.relative, directory.depth),
            Ok(false) => self.error(
                &directory.relative,
                "Directory changed before it could be listed",
            ),
            Err(error) => self.error(&directory.relative, error),
        }
        true
    }

    fn descend(&mut self, absolute: &Path, relative: &str, depth: usize) {
        let opened = if let Some(root) = &self.pinned {
            root.read_dir(absolute)
        } else {
            fs::read_dir(absolute)
        };
        let directory = match opened {
            Ok(directory) => directory,
            Err(error) => {
                self.error(relative, error);
                return;
            }
        };
        let mut children = Vec::new();
        for entry in directory {
            if self.cancellation.requested() {
                break;
            }
            match entry {
                Ok(entry) => children.push(absolute.join(entry.file_name())),
                Err(error) => self.error(relative, error),
            }
        }
        if let Some(ignore) = &mut self.ignore {
            ignore.visit(
                if relative == "." { "" } else { relative },
                children
                    .iter()
                    .any(|path| path.file_name().is_some_and(|name| name == ".gitignore")),
            );
        }
        children.sort();
        self.pending
            .extend(children.into_iter().rev().map(|absolute| Pending {
                absolute,
                depth: depth + 1,
                explicit: false,
            }));
    }
}

fn glob(value: Option<&str>, error: &str) -> Result<Pattern, String> {
    let text = value
        .filter(|text| !text.is_empty() && !text.contains('\0'))
        .ok_or(error)?;
    Ok(Pattern::new(text)?)
}

/// As in ignore rules, a trailing `/` names directories and does not anchor.
fn exclusion(value: &Value, error: &str) -> Result<(Pattern, bool), String> {
    let text = value.as_str().ok_or(error)?;
    let trimmed = text.trim_end_matches('/');
    Ok((glob(Some(trimmed), error)?, trimmed.len() != text.len()))
}

fn relative(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Path is outside the working directory")?;
    let relative = relative.to_str().ok_or("Path is not UTF-8")?.to_owned();
    #[cfg(windows)]
    let relative = relative.replace('\\', "/");
    if relative.is_empty() {
        Ok(".".into())
    } else {
        Ok(relative)
    }
}
