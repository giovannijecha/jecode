use crate::disk::owned::{self, Marker};
use crate::json::Value;
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};

const MARKER: &str = ".jecode-tmp.json";
const OWNERSHIP: Marker = Marker {
    name: MARKER,
    format: "jecode.temporary",
    label: "Temporary",
    max_bytes: None,
};

/// Disposable working files belong to a folder and a resumable session.
pub struct Area {
    path: PathBuf,
    /// The home that owns this area; every folder below it on the way to
    /// the area is created and checked as an ordinary directory.
    boundary: PathBuf,
    project: PathBuf,
    session: String,
    establishment: std::sync::Arc<std::sync::Mutex<Establishment>>,
}

#[derive(Default)]
struct Establishment {
    #[cfg(target_os = "linux")]
    short: Option<short::Alias>,
}

impl Establishment {
    fn command_temp(&mut self, root: &Path) -> Option<&Path> {
        #[cfg(target_os = "linux")]
        if short::needed(root) {
            if !self
                .short
                .as_ref()
                .is_some_and(|alias| alias.points_at(root))
            {
                self.short = short::Alias::create(root).ok();
            }
            return self.short.as_ref().map(short::Alias::path);
        }
        let _ = root;
        None
    }
}

mod delegated;
#[cfg(test)]
mod delegated_tests;
#[cfg(target_os = "linux")]
mod short;
pub use delegated::find;

impl Area {
    /// The area at `path`, owned by the home `boundary` that contains it.
    pub fn new(
        boundary: &Path,
        path: PathBuf,
        project: PathBuf,
        session: &str,
    ) -> Result<Self, String> {
        if !path.is_absolute()
            || !crate::storage::valid_id(session)
            || path == boundary
            || !path.starts_with(boundary)
        {
            return Err("Invalid temporary area identity".into());
        }
        Ok(Self {
            path,
            boundary: boundary.to_path_buf(),
            project,
            session: session.into(),
            establishment: Default::default(),
        })
    }

    /// This area, for an agent the owning agent delegates to.
    pub fn share(&self) -> Self {
        Self {
            path: self.path.clone(),
            boundary: self.boundary.clone(),
            project: self.project.clone(),
            session: self.session.clone(),
            establishment: std::sync::Arc::clone(&self.establishment),
        }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// An existing entry, found without creating the area.
    pub fn existing(&self, alias: &str) -> Option<(PathBuf, PathBuf)> {
        crate::disk::metadata_if_present(&self.path)
            .ok()
            .flatten()?;
        self.file(alias, false).ok()
    }

    /// An absolute path in this area, with an empty result for the root itself.
    pub fn relative_path(&self, value: &str) -> Option<String> {
        let path = environment_path(Path::new(value));
        let base = environment_path(&self.path);
        #[cfg(windows)]
        {
            let mut path = path.to_string_lossy().into_owned();
            let bytes = path.as_bytes();
            if bytes.len() >= 3
                && bytes[0] == b'/'
                && bytes[1].is_ascii_alphabetic()
                && bytes[2] == b'/'
            {
                path = format!("{}:{}", char::from(bytes[1]), &path[2..]);
            }
            let base = base.to_string_lossy();
            let prefix = path.get(..base.len())?;
            if prefix.eq_ignore_ascii_case(&base) {
                let suffix = &path[base.len()..];
                if suffix.is_empty() {
                    return Some(String::new());
                }
                return suffix.strip_prefix('/').map(str::to_string);
            }
            None
        }
        #[cfg(not(windows))]
        {
            if let Ok(relative) = path.strip_prefix(&base) {
                return Some(relative.to_string_lossy().into_owned());
            }
            #[cfg(target_os = "linux")]
            if path.starts_with("/tmp")
                && let Some(alias) = &self.establishment.lock().unwrap().short
            {
                // Resolve the logical name against the owned area, never by
                // following a link in /tmp supplied by the caller.
                return path
                    .strip_prefix(alias.path())
                    .ok()
                    .map(|relative| relative.to_string_lossy().into_owned());
            }
            None
        }
    }

    pub fn instructions(&self) -> String {
        let state = Value::object([
            (
                "path",
                Value::string(environment_path(&self.path).to_string_lossy()),
            ),
            ("file_path_format", Value::string("tmp:relative/path")),
            ("absolute_file_paths", Value::Bool(true)),
            (
                "list_search_directories",
                Value::string("tmp: or tmp:subdir/ (own area only)"),
            ),
            ("write_creates_parents", Value::Bool(true)),
            (
                "execute_environment",
                Value::Array(
                    variables(&environment_path(&self.path))
                        .iter()
                        .map(|name| Value::string(*name))
                        .collect(),
                ),
            ),
            ("lifetime", Value::string("session_including_resume")),
            (
                "saved_outputs_and_history",
                Value::string("separate_storage"),
            ),
        ]);
        format!("Session temporary area:\n{}", state.encode())
    }

    pub fn ensure(&self) -> Result<PathBuf, String> {
        // Parallel acquisitions share this area. Publish its ownership record
        // completely before another caller validates it or creates artifacts.
        let _establishment = self.establishment.lock().unwrap();
        self.ensure_owned()
    }

    pub(crate) fn export(&self, command: &mut std::process::Command) -> Result<(), String> {
        let mut establishment = self.establishment.lock().unwrap();
        let root = self.ensure_owned()?;
        let conventional = establishment.command_temp(&root);
        export_paths(command, &root, conventional);
        Ok(())
    }

    fn ensure_owned(&self) -> Result<PathBuf, String> {
        // Only the owned folders between the home and the area are created.
        let parents: Vec<_> = self
            .path
            .ancestors()
            .take_while(|path| *path != self.boundary)
            .collect();
        for path in parents.into_iter().rev() {
            private_directory(path)?;
        }
        let root = fs::canonicalize(&self.path)
            .map_err(|error| format!("Could not resolve temporary area: {error}"))?;
        self.owned_directory(root.clone()).ensure()?;
        Ok(root)
    }

    /// Inspect without creating a missing area. Removal includes the marker and root.
    pub(crate) fn prepare_removal(&self) -> Result<Option<owned::Removal>, String> {
        self.owned_directory(self.path.clone())
            .prepare_removal(owned::Links::Unlink)
    }

    fn identity(&self) -> Value {
        OWNERSHIP.identity(&self.project, &self.session)
    }

    /// The area's ownership, checked from its home down. `path` is the area
    /// as configured or as resolved, so the home is found at the same depth.
    fn owned_directory(&self, path: PathBuf) -> owned::Directory {
        let depth = self
            .path
            .strip_prefix(&self.boundary)
            .map_or(0, |below| below.components().count());
        let boundary = path.ancestors().nth(depth).unwrap_or(&path).to_path_buf();
        owned::Directory::new(path, boundary, OWNERSHIP, self.identity())
    }

    pub fn file(&self, alias: &str, create_parents: bool) -> Result<(PathBuf, PathBuf), String> {
        let relative = relative(alias)?;
        let root = self.ensure()?;
        let parts: Vec<_> = relative.components().collect();
        let mut path = root.clone();
        for (index, part) in parts.iter().enumerate() {
            path.push(part.as_os_str());
            let parent = index + 1 < parts.len();
            if parent && create_parents {
                private_directory(&path)?;
            } else {
                match inspect(&path) {
                    Ok(metadata) if parent && !metadata.is_dir() => {
                        return Err("Temporary file parent must be a directory".into());
                    }
                    Ok(_) => {}
                    Err(_) if create_parents && !parent && !path.try_exists().unwrap_or(true) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok((root, path))
    }
}

fn private_directory(path: &Path) -> Result<(), String> {
    crate::disk::ensure_private_directory(path)
        .map(|_| ())
        .map_err(|error| format!("Could not prepare temporary area: {error}"))
}

/// A `tmp:` alias as a relative path inside an area.
fn relative(alias: &str) -> Result<PathBuf, String> {
    let relative = PathBuf::from(alias.replace('\\', "/"));
    if relative.as_os_str().is_empty()
        || relative.components().any(|part| match part {
            Component::Normal(name) => !alias_name(&name.to_string_lossy()),
            _ => true,
        })
    {
        return Err(
            "tmp: must name a relative file without traversal or reserved metadata paths".into(),
        );
    }
    Ok(relative)
}

/// Names returned by discovery must round-trip through the same alias grammar.
pub(crate) fn alias_name(name: &str) -> bool {
    !name.contains([':', '\\']) && !reserved_name(name)
}

pub(crate) fn reserved_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(MARKER)
}

fn inspect(path: &Path) -> Result<Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect temporary path: {error}"))?;
    if crate::disk::linked(&metadata) {
        return Err("Temporary area contains a link or junction; it was left unchanged".into());
    }
    Ok(metadata)
}

/// The explicit JECODE_TMP path stays stable across resumes. Conventional
/// variables may use a shorter spelling for pathname-limited OS interfaces.
fn export_paths(command: &mut std::process::Command, root: &Path, conventional: Option<&Path>) {
    let value = environment_path(root);
    for &name in variables(&value) {
        let path = if name == "JECODE_TMP" {
            value.as_path()
        } else {
            conventional.unwrap_or(&value)
        };
        command.env(name, path);
    }
}

/// The variables that name an area, given its environment path. Windows
/// programs read TEMP and TMP through GetTempPathW, which appends a separator;
/// a 260-unit path exceeds its MAX_PATH + 1 buffer once the NUL is included.
/// With such a TMP, a program cmd.exe starts stays suspended, as Volta's node
/// shim does. An area that deep, such as a collaborator's under a long home,
/// keeps the inherited TEMP and TMP.
fn variables(_value: &Path) -> &'static [&'static str] {
    const ALL: &[&str] = &["JECODE_TMP", "TMPDIR", "TEMP", "TMP"];
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const MAX_PATH: usize = 260;
        if _value.as_os_str().encode_wide().count() >= MAX_PATH {
            return &ALL[..2];
        }
    }
    ALL
}

/// Win32 extended paths are unsuitable for Git Bash and many child programs.
pub fn environment_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        let text = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            text.strip_prefix(r"\\?\").unwrap_or(&text).into()
        };
        PathBuf::from(text.replace('\\', "/"))
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod removal_tests;
#[cfg(all(test, target_os = "linux"))]
mod socket_tests;
#[cfg(test)]
mod tests;
