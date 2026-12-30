//! Session-owned attachment storage. Each asset keeps the exact imported bytes
//! under `<id>/<name>` and its metadata in `<id>.json`; an optional
//! `<id>.view.png` or `.jpg` holds an embeddable image derived from it, for
//! formats providers cannot take and for oversized images, which every later
//! request would otherwise upload again.

use super::{Attachment, Kind, media};
use crate::cancel::Cancellation;
use crate::json::{self, Value};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

mod collection;
#[cfg(test)]
mod permissions_tests;

/// Largest file an attachment may hold.
pub const LIMIT: u64 = 1024 * 1024 * 1024;
const HEAD: usize = 64 * 1024;
/// Large still images may get a lower-detail derived view to reduce upload
/// size on every request.
const VIEW_BYTES: u64 = 512 * 1024;
const VIEW_SIDE: u32 = 2048;
/// The native converter receives image bytes in memory. Above this size,
/// preserving the original avoids an allocation proportional to the file.
const VIEW_CONVERT_MAX: u64 = 16 * 1024 * 1024;
const PDF_SCAN: u64 = 64 * 1024 * 1024;
const SIDECARS: [&str; 5] = ["json", "partial", "view.png", "view.jpg", "view.partial"];

#[derive(Clone)]
pub struct Pool {
    directory: PathBuf,
    home: Option<PathBuf>,
    redactor: crate::redact::Redactor,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Pool")
            .field("directory", &self.directory)
            .finish()
    }
}

pub struct Stored {
    pub attachment: Attachment,
    pub path: PathBuf,
    pub source: Option<String>,
}

impl Pool {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            home: None,
            redactor: crate::redact::Redactor::empty(),
        }
    }

    pub(crate) fn for_session(home: &Path, directory: PathBuf) -> Self {
        Self {
            home: Some(home.to_path_buf()),
            ..Self::new(directory)
        }
    }

    fn check_scope(&self) -> Result<(), String> {
        if let Some(home) = &self.home {
            crate::disk::inspect_owned(home, &self.directory)?;
        }
        Ok(())
    }

    pub(crate) fn with_redactor(mut self, redactor: crate::redact::Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    pub(crate) fn include_redactor(&mut self, redactor: crate::redact::Redactor) {
        self.redactor.include(redactor);
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        self.redactor.text(text)
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Copies a regular file into the pool. The copy is independent of the
    /// source, which may change or disappear afterwards.
    pub fn import_file(
        &self,
        source: &Path,
        cancellation: &Cancellation,
    ) -> Result<Attachment, String> {
        let shown = source.display();
        let metadata =
            fs::metadata(source).map_err(|error| format!("Cannot attach {shown}: {error}"))?;
        if !metadata.is_file() {
            return Err(format!("Cannot attach {shown}: not a regular file"));
        }
        if metadata.len() > LIMIT {
            return Err(format!(
                "Cannot attach {shown}: larger than {}",
                super::size(LIMIT)
            ));
        }
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment".into());
        let mut input =
            File::open(source).map_err(|error| format!("Cannot attach {shown}: {error}"))?;
        let canonical = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        self.store(
            &name,
            &mut input,
            Some(crate::scratch::environment_path(&canonical)),
            cancellation,
            true,
        )
    }

    /// Copies from an already-opened regular file handle verified by the caller,
    /// avoiding a second path lookup between format detection and import.
    pub fn import_open_file(
        &self,
        source: &Path,
        input: &mut File,
        size: u64,
        cancellation: &Cancellation,
    ) -> Result<Attachment, String> {
        let shown = source.display();
        if size > LIMIT {
            return Err(format!(
                "Cannot attach {shown}: larger than {}",
                super::size(LIMIT)
            ));
        }
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment".into());
        self.store(
            &name,
            input,
            Some(crate::scratch::environment_path(source)),
            cancellation,
            true,
        )
    }

    pub fn import_bytes(&self, name: &str, bytes: &[u8]) -> Result<Attachment, String> {
        self.store(name, &mut &bytes[..], None, &Cancellation::default(), true)
    }

    /// Parser annotations are replayed from their original bytes, so a
    /// provider view would never be used.
    pub(crate) fn import_bytes_original(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<Attachment, String> {
        self.store(name, &mut &bytes[..], None, &Cancellation::default(), false)
    }

    fn store(
        &self,
        name: &str,
        input: &mut dyn Read,
        source: Option<PathBuf>,
        cancellation: &Cancellation,
        make_view: bool,
    ) -> Result<Attachment, String> {
        let id = super::new_id();
        let folder = self.directory.join(&id);
        let file = disk_name(name);
        // Originals, views and metadata can contain sensitive data. Secure
        // their common parent before creating any asset, including partials.
        self.check_scope()?;
        prepare_directory(&self.directory)?;
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&folder)
        };
        #[cfg(windows)]
        let created = fs::create_dir(&folder);
        created.map_err(|error| format!("Cannot create attachment directory: {error}"))?;
        let result = (|| {
            let path = folder.join(&file);
            let size = copy(input, &path, cancellation)?;
            let attachment = describe(&id, name, &path, size)?;
            if make_view && attachment.kind() == Kind::Image && !direct(&attachment) {
                let data = fs::read(&path).map_err(|error| error.to_string())?;
                // Without a converter the original stays attached; the model
                // receives a note instead of an image part.
                if let Ok((extension, bytes)) = super::capture::convert(&data, cancellation) {
                    write_new(&self.view_path(&id, extension), &bytes)?;
                }
            } else if make_view && derive_view(&attachment) {
                let data = fs::read(&path).map_err(|error| error.to_string())?;
                // Without a converter, or when it saves nothing, the original
                // remains the view.
                if let Ok((extension, bytes)) = super::capture::convert(&data, cancellation)
                    && (bytes.len() as u64) < attachment.size
                {
                    write_new(&self.view_path(&id, extension), &bytes)?;
                }
            }
            let mut record = attachment.value();
            if let Value::Object(fields) = &mut record {
                fields.insert("format".into(), Value::string("jecode.attachment"));
                fields.insert("version".into(), Value::number(1));
                fields.insert("file".into(), Value::string(&file));
                fields.insert("imported".into(), Value::number(crate::storage::now()));
                if let Some(source) = &source {
                    fields.insert("source".into(), Value::string(source.to_string_lossy()));
                }
            }
            write_new(
                &self.directory.join(format!("{id}.json")),
                record.pretty().as_bytes(),
            )?;
            Ok(attachment)
        })();
        if result.is_err() {
            let _ = self.remove(&id);
        }
        result
    }

    pub fn load(&self, id: &str) -> Result<Stored, String> {
        if !super::valid_id(id) {
            return Err(format!("Unknown attachment: {id}"));
        }
        self.verify_directory()?;
        let record_path = self.directory.join(format!("{id}.json"));
        let text = read_verified_string(&record_path, &format!("Attachment {id}"))?;
        let record = json::parse(&text)?;
        let file = record
            .get("file")
            .and_then(Value::as_str)
            .filter(|file| *file == disk_name(file))
            .ok_or("Attachment metadata is damaged")?;
        let folder = self.directory.join(id);
        verify_ordinary_directory(&folder, &format!("Attachment {id}"))?;
        let path = folder.join(file);
        verify_regular_file(&path, &format!("Attachment {id}"))?;
        let attachment = Attachment::parse(&record)?;
        if attachment.id != id {
            return Err(format!(
                "Attachment {id} metadata has a different identifier"
            ));
        }
        Ok(Stored {
            attachment,
            path,
            source: record.get("source").and_then(Value::as_str).map(Into::into),
        })
    }

    /// Reads the original attachment bytes after verifying that neither the pool
    /// directory nor the asset path is a link or special file.
    pub fn read_bytes(&self, id: &str) -> Result<Vec<u8>, String> {
        let stored = self.load(id)?;
        read_verified_bytes(&stored.path, &format!("Attachment {id}"))
    }

    /// The image bytes for embedding, if the pool has a usable form.
    pub fn view(&self, attachment: &Attachment) -> Result<Option<(String, Vec<u8>)>, String> {
        let stored = self.load(&attachment.id)?;
        for (extension, media) in [("png", "image/png"), ("jpg", "image/jpeg")] {
            let view_path = self.view_path(&attachment.id, extension);
            let Some(meta) = crate::disk::metadata_if_present(&view_path).map_err(|error| {
                format!("Cannot inspect attachment view {}: {error}", attachment.id)
            })?
            else {
                continue;
            };
            if crate::disk::linked(&meta) || !meta.is_file() {
                return Err(format!(
                    "Attachment view {} is a link or non-regular file",
                    attachment.id
                ));
            }
            let bytes =
                read_verified_bytes(&view_path, &format!("Attachment view {}", attachment.id))?;
            return Ok(Some((media.into(), bytes)));
        }
        if direct(&stored.attachment) {
            let bytes =
                read_verified_bytes(&stored.path, &format!("Attachment {}", attachment.id))?;
            return Ok(Some((stored.attachment.media, bytes)));
        }
        Ok(None)
    }

    fn verify_directory(&self) -> Result<(), String> {
        self.check_scope()?;
        let Some(metadata) = crate::disk::metadata_if_present(&self.directory)
            .map_err(|error| format!("Cannot inspect attachment storage: {error}"))?
        else {
            return Err("Attachment storage is unavailable".into());
        };
        if !crate::disk::ordinary_directory(&metadata) {
            return Err("Attachment storage is not an ordinary directory".into());
        }
        Ok(())
    }

    fn view_path(&self, id: &str, extension: &str) -> PathBuf {
        self.directory.join(format!("{id}.view.{extension}"))
    }

    /// Copies referenced assets (payload, metadata and derived views) into
    /// `target`. Already-present assets in `target` are verified before reuse.
    /// Returns only newly copied IDs so a failed session switch can undo them.
    pub fn copy_assets_to(
        &self,
        target: &Pool,
        ids: &BTreeSet<String>,
    ) -> Result<Vec<String>, String> {
        if ids.is_empty() || self.directory == target.directory {
            return Ok(Vec::new());
        }
        target.check_scope()?;
        let fresh = crate::disk::metadata_if_present(&target.directory)
            .map_err(|error| format!("Cannot inspect target storage: {error}"))?
            .is_none();
        prepare_directory(&target.directory)?;
        let mut created = Vec::new();
        if let Err(error) = self.copy_assets(target, ids, &mut created) {
            for id in created {
                let _ = target.remove(&id);
            }
            if fresh
                && target.check_scope().is_ok()
                && fs::remove_dir(&target.directory).is_ok()
                && target.home.is_some()
                && let Some(session) = target.directory.parent()
            {
                let _ = fs::remove_dir(session);
            }
            return Err(error);
        }
        Ok(created)
    }

    fn copy_assets(
        &self,
        target: &Pool,
        ids: &BTreeSet<String>,
        copied: &mut Vec<String>,
    ) -> Result<(), String> {
        for id in ids {
            if !super::valid_id(id) {
                return Err(format!("Invalid attachment identifier: {id}"));
            }
            let stored = self.load(id)?;
            self.check_sidecars(id, false)?;
            let target_record = target.directory.join(format!("{id}.json"));
            if crate::disk::metadata_if_present(&target_record)
                .map_err(|error| format!("Could not inspect target attachment {id}: {error}"))?
                .is_some()
            {
                let existing = target.load(id)?;
                if existing.attachment != stored.attachment {
                    return Err(format!(
                        "Target attachment {id} does not match source metadata"
                    ));
                }
                target.check_sidecars(id, false)?;
                if !same_payload(&stored.path, &existing.path, stored.attachment.size)
                    .map_err(|error| format!("Cannot compare attachment {id}: {error}"))?
                {
                    return Err(format!("Target attachment {id} payload mismatch"));
                }
                continue;
            }
            let file_name = stored
                .path
                .file_name()
                .ok_or_else(|| format!("Attachment {id} has no filename"))?;
            let destination_dir = target.directory.join(id);
            target.check_sidecars(id, true)?;
            {
                #[cfg(unix)]
                let created = {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(&destination_dir)
                };
                #[cfg(windows)]
                let created = fs::create_dir(&destination_dir);
                created.map_err(|error| {
                    format!("Could not create attachment directory {id}: {error}")
                })?;
                copied.push(id.clone());
                let destination_file = destination_dir.join(file_name);
                let mut source_file = crate::disk::open_regular_read(&stored.path)
                    .map_err(|error| format!("Could not read attachment {id}: {error}"))?;
                let size = copy(
                    &mut source_file,
                    &destination_file,
                    &Cancellation::default(),
                )?;
                if size != stored.attachment.size {
                    return Err(format!("Attachment {id} payload size mismatch"));
                }
                for extension in ["png", "jpg"] {
                    let source_view = self.view_path(id, extension);
                    let Some(meta) =
                        crate::disk::metadata_if_present(&source_view).map_err(|error| {
                            format!("Could not inspect attachment view {id}: {error}")
                        })?
                    else {
                        continue;
                    };
                    if !meta.is_file() || crate::disk::linked(&meta) {
                        return Err(format!(
                            "Attachment view {id} is a link or non-regular file"
                        ));
                    }
                    let bytes =
                        read_verified_bytes(&source_view, &format!("Attachment view {id}"))?;
                    write_new(&target.view_path(id, extension), &bytes)?;
                }
                let record_bytes = read_verified_bytes(
                    &self.directory.join(format!("{id}.json")),
                    &format!("Attachment metadata {id}"),
                )?;
                write_new(&target_record, &record_bytes)?;
            }
        }
        Ok(())
    }

    fn check_sidecars(&self, id: &str, require_absent: bool) -> Result<(), String> {
        for suffix in SIDECARS {
            let path = self.directory.join(format!("{id}.{suffix}"));
            if let Some(meta) = crate::disk::metadata_if_present(&path)
                .map_err(|error| format!("Cannot inspect attachment {id}.{suffix}: {error}"))?
            {
                if crate::disk::linked(&meta) || !meta.is_file() {
                    return Err(format!(
                        "Attachment {id}.{suffix} is a link or non-regular file"
                    ));
                }
                if require_absent {
                    return Err(format!("Attachment {id}.{suffix} already exists"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn remove_asset(&self, id: &str) -> Result<bool, String> {
        self.remove(id)
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        if !super::valid_id(id) {
            return Err(format!("Invalid attachment identifier: {id}"));
        }
        self.verify_directory()?;
        let mut removed = false;
        let dir = self.directory.join(id);
        match crate::disk::metadata_if_present(&dir) {
            Ok(Some(metadata)) if crate::disk::linked(&metadata) => {
                return Err(format!(
                    "Attachment entry {id} is a link or reparse point; it was left unchanged"
                ));
            }
            Ok(Some(metadata)) if metadata.is_dir() => {
                fs::remove_dir_all(&dir)
                    .map_err(|error| format!("Could not remove attachment {id}: {error}"))?;
                removed = true;
            }
            Ok(Some(_)) => {
                fs::remove_file(&dir)
                    .map_err(|error| format!("Could not remove attachment {id}: {error}"))?;
                removed = true;
            }
            Ok(None) => {}
            Err(error) => {
                return Err(format!("Could not inspect attachment {id}: {error}"));
            }
        }
        for suffix in SIDECARS {
            let path = self.directory.join(format!("{id}.{suffix}"));
            match crate::disk::metadata_if_present(&path) {
                Ok(Some(metadata)) if crate::disk::linked(&metadata) => {
                    return Err(format!(
                        "Attachment sidecar {id}.{suffix} is a link or reparse point; it was left unchanged"
                    ));
                }
                Ok(Some(_)) => {
                    fs::remove_file(&path).map_err(|error| {
                        format!("Could not remove attachment file {id}.{suffix}: {error}")
                    })?;
                    removed = true;
                }
                Ok(None) => {}
                Err(error) => {
                    return Err(format!(
                        "Could not inspect attachment file {id}.{suffix}: {error}"
                    ));
                }
            }
        }
        Ok(removed)
    }
}

/// Attachment ids mentioned in serialized data.
pub fn references(bytes: &[u8]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut at = 0;
    while let Some(offset) = bytes[at..].windows(4).position(|window| window == b"att-") {
        let start = at + offset;
        let end = start
            + 4
            + bytes[start + 4..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit() || **byte == b'-')
                .count();
        let id = String::from_utf8_lossy(&bytes[start..end]).into_owned();
        if super::valid_id(&id) {
            found.insert(id);
        }
        at = end;
    }
    found
}

fn verify_ordinary_directory(path: &Path, label: &str) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| format!("{label} is no longer stored"))?;
    if !crate::disk::ordinary_directory(&metadata) {
        return Err(format!("{label} directory is a link or non-directory"));
    }
    Ok(())
}

fn verify_regular_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| format!("{label} is no longer stored"))?;
    if crate::disk::linked(&metadata) || !metadata.is_file() {
        return Err(format!("{label} is a link or non-regular file"));
    }
    Ok(())
}

fn read_verified_bytes(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    let mut file = crate::disk::open_regular_read(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("{label} is no longer stored")
        } else {
            format!("Cannot read {label}: {error}")
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read {label}: {error}"))?;
    Ok(bytes)
}

fn read_verified_string(path: &Path, label: &str) -> Result<String, String> {
    let bytes = read_verified_bytes(path, label)?;
    String::from_utf8(bytes).map_err(|error| format!("Cannot read {label}: {error}"))
}

fn same_payload(source: &Path, target: &Path, size: u64) -> std::io::Result<bool> {
    let mut source = crate::disk::open_regular_read(source)?;
    let mut target = crate::disk::open_regular_read(target)?;
    if source.metadata()?.len() != size || target.metadata()?.len() != size {
        return Ok(false);
    }
    let mut a = vec![0; 64 * 1024];
    let mut b = vec![0; a.len()];
    loop {
        let count = source.read(&mut a)?;
        if count == 0 {
            return Ok(true);
        }
        target.read_exact(&mut b[..count])?;
        if a[..count] != b[..count] {
            return Ok(false);
        }
    }
}

fn direct(attachment: &Attachment) -> bool {
    media::VIEW_IMAGES.contains(&attachment.media.as_str())
}

/// A still PNG or JPEG worth a derived view. GIF and WebP stay unchanged:
/// the converter cannot keep animation or read WebP. Larger files stay direct
/// because the converter would load their entire contents into memory.
fn derive_view(attachment: &Attachment) -> bool {
    matches!(attachment.media.as_str(), "image/png" | "image/jpeg")
        && attachment.size <= VIEW_CONVERT_MAX
        && (attachment.size > VIEW_BYTES
            || attachment.width.max(attachment.height).unwrap_or(0) > VIEW_SIDE)
}

fn describe(id: &str, name: &str, path: &Path, size: u64) -> Result<Attachment, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut head = Vec::with_capacity(HEAD);
    (&mut file)
        .take(HEAD as u64)
        .read_to_end(&mut head)
        .map_err(|error| error.to_string())?;
    let detected = media::detect(&head, name, size <= HEAD as u64);
    let pages = if detected.media == "application/pdf" {
        let mut data = Vec::new();
        File::open(path)
            .and_then(|file| file.take(PDF_SCAN).read_to_end(&mut data))
            .map_err(|error| error.to_string())?;
        media::pdf_pages(&data)
    } else {
        None
    };
    Ok(Attachment {
        id: id.into(),
        name: name.into(),
        media: detected.media,
        size,
        width: detected.width,
        height: detected.height,
        pages,
    })
}

fn prepare_directory(path: &Path) -> Result<(), String> {
    let failure = |error| format!("Cannot prepare private attachment storage: {error}");
    crate::disk::ensure_private_directory(path).map_err(failure)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = fs::symlink_metadata(path).map_err(failure)?;
        let mut permissions = metadata.permissions();
        if permissions.mode() & 0o077 != 0 {
            permissions.set_mode(permissions.mode() & !0o077);
            fs::set_permissions(path, permissions).map_err(failure)?;
        }
    }
    #[cfg(windows)]
    crate::auth::protect_directory(path)
        .map_err(|error| format!("Cannot prepare private attachment storage: {error}"))?;
    Ok(())
}

fn private_file(path: &Path) -> std::io::Result<File> {
    crate::disk::private_options()
        .write(true)
        .create_new(true)
        .open(path)
}

fn copy(input: &mut dyn Read, path: &Path, cancellation: &Cancellation) -> Result<u64, String> {
    let mut output =
        private_file(path).map_err(|error| format!("Cannot create attachment copy: {error}"))?;
    let mut buffer = vec![0; 1024 * 1024];
    let mut size = 0u64;
    loop {
        if cancellation.requested() {
            return Err("Attachment import cancelled".into());
        }
        let read = input
            .read(&mut buffer)
            .map_err(|error| format!("Cannot read attachment source: {error}"))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > LIMIT {
            return Err(format!("Attachment is larger than {}", super::size(LIMIT)));
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| format!("Cannot write attachment copy: {error}"))?;
    }
    output
        .sync_all()
        .map_err(|error| format!("Cannot write attachment copy: {error}"))?;
    Ok(size)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_extension("partial");
    let mut file = private_file(&partial)
        .map_err(|error| format!("Cannot write attachment metadata: {error}"))?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&partial, path));
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        return Err(format!("Cannot write attachment metadata: {error}"));
    }
    Ok(())
}

/// A file name valid on Windows and Unix. The original name stays in metadata.
pub fn disk_name(name: &str) -> String {
    let mut clean = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .trim_start()
        .to_owned();
    let stem = clean
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        clean.insert(0, '_');
    }
    if clean.is_empty() || clean == "." || clean == ".." {
        clean = "attachment".into();
    }
    if clean.len() > 120 {
        let extension = clean
            .rsplit_once('.')
            .map(|(_, extension)| extension)
            .filter(|extension| extension.len() <= 16)
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        let end = clean.floor_char_boundary(120 - extension.len());
        clean = format!("{}{extension}", &clean[..end]);
    }
    clean
}
