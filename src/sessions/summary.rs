use super::{
    Document, Store, Summary,
    document::{integer, string},
    identifier,
    storage::reject_special,
};
use crate::disk::private_options;
use crate::json::{self, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

const LIMIT: u64 = 64 * 1024;
pub(super) const PREVIEW_CHARS: usize = 100;

/// The credential may have been configured after the journal and cache were
/// written. At the cutoff, withhold any suffix that could start a credential.
pub(crate) fn masked_preview(preview: &str, redactor: &crate::redact::Redactor) -> String {
    let complete = preview.chars().count() < PREVIEW_CHARS;
    let (_, bytes) = redactor.byte_prefix(preview.as_bytes(), complete);
    let mut text = String::from_utf8(bytes).expect("masking preserves UTF-8");
    if let Some((end, _)) = text.char_indices().nth(PREVIEW_CHARS) {
        text.truncate(end);
    }
    text.truncate(text.trim_end().len());
    text
}

#[derive(PartialEq)]
pub(super) struct Stamp {
    bytes: u64,
    modified: String,
}

pub(super) fn stamp(store: &Store, id: &str) -> Option<Stamp> {
    let path = store.journal_path(id);
    reject_special(&path).ok()?;
    let metadata = fs::metadata(path).ok()?;
    Some(Stamp {
        bytes: metadata.len(),
        modified: metadata
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos()
            .to_string(),
    })
}

fn path(store: &Store, id: &str) -> PathBuf {
    store.summary_path(id)
}

/// Reads and validates a session summary cache in one pass, returning its
/// recorded working directory alongside the summary. Returns `None` if the
/// cache is missing, stale or invalid so callers fall back to the journal.
pub(super) fn load_any(store: &Store, id: &str, stamp: &Stamp) -> Option<(PathBuf, Summary)> {
    let path = path(store, id);
    reject_special(&path).ok()?;
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > LIMIT {
        return None;
    }
    let value = json::parse(&text).ok()?;
    if value.get("format").and_then(Value::as_str) != Some("jecode.session.summary")
        || value.get("format_version") != Some(&Value::number(3))
        || string(&value, "id").ok()? != id
        || integer(&value, "journal_bytes").ok()? != stamp.bytes
        || string(&value, "journal_modified").ok()? != stamp.modified
    {
        return None;
    }
    let working_directory = PathBuf::from(string(&value, "working_directory").ok()?);
    let title = string(&value, "title").ok()?;
    let preview = string(&value, "preview").ok()?;
    if [preview, title]
        .iter()
        .any(|text| text.chars().count() > PREVIEW_CHARS || text.chars().any(char::is_control))
    {
        return None;
    }
    let backend = value.get("backend")?.as_str()?;
    let model = super::document::parse_model(&value).ok()?;
    if crate::backend::validate_id(backend).is_err() {
        return None;
    }
    Some((
        working_directory,
        Summary {
            id: id.into(),
            title: title.into(),
            code: String::new(),
            preview: preview.into(),
            created: integer(&value, "created_at_unix_ms").ok()?,
            prompts: value.get("prompts")?.as_usize()?,
            backend: backend.into(),
            model: super::document::model_label(model.as_deref()).into(),
            updated: integer(&value, "updated_at_unix_ms").ok()?,
        },
    ))
}

#[cfg(test)]
pub(super) fn load(store: &Store, id: &str, stamp: &Stamp) -> Option<Summary> {
    let (directory, summary) = load_any(store, id, stamp)?;
    super::same_directory(&directory, &store.directory).then_some(summary)
}

pub(super) fn save(
    store: &Store,
    document: &Document,
    preview: &str,
    prompts: usize,
    observed: &Stamp,
) -> Result<(), String> {
    if stamp(store, &document.id).as_ref() != Some(observed) {
        return Ok(());
    }
    let value = Value::object([
        ("format", Value::string("jecode.session.summary")),
        ("format_version", Value::number(3)),
        ("id", Value::string(&document.id)),
        (
            "working_directory",
            Value::string(document.directory.to_string_lossy()),
        ),
        (
            "title",
            Value::string(document.title.as_deref().unwrap_or_default()),
        ),
        ("preview", Value::string(preview)),
        ("prompts", Value::number(prompts)),
        ("created_at_unix_ms", Value::number(document.created)),
        ("backend", Value::string(&document.backend)),
        (
            "model",
            document.model.as_ref().map_or(Value::Null, Value::string),
        ),
        ("updated_at_unix_ms", Value::number(document.updated)),
        ("journal_bytes", Value::number(observed.bytes)),
        ("journal_modified", Value::string(&observed.modified)),
    ]);
    let bytes = value.encode();
    if bytes.len() as u64 > LIMIT {
        return Ok(());
    }
    let path = path(store, &document.id);
    reject_special(&path)?;
    let temporary = path.with_extension(format!("tmp-{}", identifier()));
    let mut file = private_options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let written = file
        .write_all(bytes.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
