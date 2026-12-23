use super::{boolean, string};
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
        Value::object([
            ("hidden", Value::number(self.hidden)),
            ("ignored", Value::number(self.ignored)),
            ("links", Value::number(self.links)),
            ("binary", Value::number(self.binary)),
            ("non_utf8", Value::number(self.non_utf8)),
            ("other", Value::number(self.other)),
        ])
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
    /// The name results use instead of a workspace-relative path.
    label: Option<String>,
}

struct ListedDirectory {
    absolute: PathBuf,
    relative: String,
    depth: usize,
}

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Output,
    Temporary,
}

pub(crate) struct Walk<'a> {
    root: &'a Path,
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
    /// A resolved reference must remain one ordinary file.
    reference: Option<ReferenceKind>,
    absolute_results: bool,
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
        let scope = relative(root, &absolute)?;
        let pattern = arguments
            .get("pattern")
            .map(|value| glob(value).ok_or("pattern must be a nonempty path glob"))
            .transpose()?;
        Ok(Self {
            root,
            cancellation,
            pending: vec![Pending {
                absolute,
                depth: 0,
                explicit: true,
                label: None,
            }],
            listed_directories: None,
            ignore: Some(Ignore::new(root)),
            pattern,
            exclusions: Vec::new(),
            include_hidden: boolean(arguments, "include_hidden", false)?,
            include_ignored: boolean(arguments, "include_ignored", false)?,
            recursive,
            reference: None,
            absolute_results: false,
            scope,
            skipped: Skipped::default(),
            errors: Vec::new(),
            errors_count: 0,
            error_bytes: 0,
        })
    }

    /// One resolved file, named by the caller's `reference` in every result
    /// and error. Project filters must not consult the reference's storage.
    pub(super) fn reference(
        reference: &str,
        absolute: PathBuf,
        kind: ReferenceKind,
        arguments: &Value,
        cancellation: &'a Cancellation,
    ) -> Result<Self, String> {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        if arguments.get("pattern").is_some() {
            return Err(match kind {
                ReferenceKind::Output => "pattern selects project paths; it does not apply to an output reference, which is searched as one stream",
                ReferenceKind::Temporary => "pattern selects project paths; it does not apply to a temporary path, which is searched as one file",
            }.into());
        }
        boolean(arguments, "include_hidden", false)?;
        boolean(arguments, "include_ignored", false)?;
        Ok(Self {
            root: Path::new(""),
            cancellation,
            ignore: None,
            pending: vec![Pending {
                absolute,
                depth: 0,
                explicit: true,
                label: Some(reference.into()),
            }],
            listed_directories: None,
            pattern: None,
            exclusions: Vec::new(),
            include_hidden: true,
            include_ignored: true,
            recursive: false,
            reference: Some(kind),
            absolute_results: false,
            scope: reference.into(),
            skipped: Skipped::default(),
            errors: Vec::new(),
            errors_count: 0,
            error_bytes: 0,
        })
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
                .map(|entry| exclusion(entry).ok_or(error))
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
        self.absolute_results = outside;
        self.scope = self.result_path(&self.scope);
        self
    }

    pub(super) fn result_path(&self, relative: &str) -> String {
        if self.absolute_results {
            crate::disk::plain(&self.root.join(relative))
        } else {
            relative.to_owned()
        }
    }

    /// True for one resolved file reference rather than a project scope.
    pub(super) fn named_file(&self) -> bool {
        self.reference.is_some()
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
        if self.error_bytes + size <= 8 * 1024 {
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
            let path = match pending
                .label
                .map_or_else(|| relative(self.root, &pending.absolute), Ok)
            {
                Ok(path) => path,
                Err(error) => {
                    self.skipped.non_utf8 += 1;
                    self.error(&pending.absolute.to_string_lossy(), error);
                    continue;
                }
            };
            if !pending.explicit && self.excluded(&path, false)? {
                continue;
            }
            let metadata = match fs::symlink_metadata(&pending.absolute) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.error(&path, error);
                    continue;
                }
            };
            // On Windows, std reports only name-surrogate reparse points
            // (symbolic links, junctions and mount points) as links. Other
            // reparse points, such as cloud-file placeholders, are content.
            let linked = metadata.file_type().is_symlink();
            if let Some(kind) = self.reference
                && (!metadata.is_file()
                    || match kind {
                        ReferenceKind::Output => linked,
                        ReferenceKind::Temporary => crate::disk::linked(&metadata),
                    })
            {
                self.error(
                    &path,
                    match kind {
                        ReferenceKind::Output => {
                            "Saved output reference no longer names a regular file"
                        }
                        ReferenceKind::Temporary => "Temporary path must refer to a regular file",
                    },
                );
                continue;
            }
            let directory = metadata.is_dir() && !linked;
            if directory && !pending.explicit && self.excluded(&path, true)? {
                continue;
            }
            let name = pending
                .absolute
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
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
        match fs::canonicalize(&directory.absolute) {
            Ok(resolved) if resolved == directory.absolute => {
                self.descend(&resolved, &directory.relative, directory.depth);
            }
            Ok(_) => self.error(
                &directory.relative,
                "Directory changed before it could be listed",
            ),
            Err(error) => self.error(&directory.relative, error),
        }
        true
    }

    fn descend(&mut self, absolute: &Path, relative: &str, depth: usize) {
        let directory = match fs::read_dir(absolute) {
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
                Ok(entry) => children.push(entry.path()),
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
                label: None,
            }));
    }
}

fn glob(value: &Value) -> Option<Pattern> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && !text.contains('\0'))
        .map(Pattern::new)
}

/// As in ignore rules, a trailing `/` names directories and does not anchor.
fn exclusion(value: &Value) -> Option<(Pattern, bool)> {
    let text = value.as_str()?;
    let directories = text.trim_end_matches('/');
    if directories.len() == text.len() {
        return glob(value).map(|pattern| (pattern, false));
    }
    glob(&Value::string(directories)).map(|pattern| (pattern, true))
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
