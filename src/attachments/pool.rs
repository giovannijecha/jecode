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

#[derive(Clone, Debug)]
pub struct Pool {
    directory: PathBuf,
}

pub struct Stored {
    pub attachment: Attachment,
    pub path: PathBuf,
    pub source: Option<String>,
}

impl Pool {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    #[cfg(test)]
    pub fn directory(&self) -> &Path {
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
            self.remove(&id);
        }
        result
    }

    pub fn load(&self, id: &str) -> Result<Stored, String> {
        if !super::valid_id(id) {
            return Err(format!("Unknown attachment: {id}"));
        }
        let text = fs::read_to_string(self.directory.join(format!("{id}.json")))
            .map_err(|_| format!("Attachment {id} is no longer stored"))?;
        let record = json::parse(&text)?;
        let file = record
            .get("file")
            .and_then(Value::as_str)
            .filter(|file| *file == disk_name(file))
            .ok_or("Attachment metadata is damaged")?;
        Ok(Stored {
            attachment: Attachment::parse(&record)?,
            path: self.directory.join(id).join(file),
            source: record.get("source").and_then(Value::as_str).map(Into::into),
        })
    }

    /// The image bytes for embedding, if the pool has a usable form.
    pub fn view(&self, attachment: &Attachment) -> Result<Option<(String, Vec<u8>)>, String> {
        let stored = self.load(&attachment.id)?;
        for (extension, media) in [("png", "image/png"), ("jpg", "image/jpeg")] {
            if let Ok(bytes) = fs::read(self.view_path(&attachment.id, extension)) {
                return Ok(Some((media.into(), bytes)));
            }
        }
        if direct(&stored.attachment) {
            let bytes = fs::read(&stored.path)
                .map_err(|error| format!("Cannot read attachment {}: {error}", attachment.id))?;
            return Ok(Some((stored.attachment.media, bytes)));
        }
        Ok(None)
    }

    fn view_path(&self, id: &str, extension: &str) -> PathBuf {
        self.directory.join(format!("{id}.view.{extension}"))
    }

    fn remove(&self, id: &str) {
        let _ = fs::remove_dir_all(self.directory.join(id));
        for suffix in ["json", "partial", "view.png", "view.jpg", "view.partial"] {
            let _ = fs::remove_file(self.directory.join(format!("{id}.{suffix}")));
        }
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
