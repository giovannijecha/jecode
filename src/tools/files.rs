use super::{edit::steps as edit_steps, required_string};
use crate::cancel::Cancellation;
use crate::{file_change::MAX_DIFF_BYTES, json::Value, redact::Redactor};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub(super) mod excerpt;
mod locking;
#[cfg(test)]
mod masking_tests;
mod mismatch;
mod page;
#[cfg(test)]
mod parent_tests;
mod staging;
mod streaming;
pub(crate) use page::read_text_page;
pub(super) use page::{read_page, read_page_file};

#[cfg(test)]
pub(super) fn read(
    root: &Path,
    arguments: &Value,
    cancellation: &crate::cancel::Cancellation,
) -> Result<Value, String> {
    let path = existing_path(root, required_string(arguments, "path")?)?;
    read_page(&path, arguments, cancellation, &Redactor::empty())
}

#[cfg(test)]
pub(super) fn write(root: &Path, arguments: &Value) -> Result<Value, String> {
    write_with_change(root, arguments, &Cancellation::default()).map(|(result, _)| result)
}

pub(super) fn write_with_change(
    root: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<(Value, Option<crate::file_change::Change>), String> {
    check_cancelled(cancellation)?;
    let path = writable_path(root, required_string(arguments, "path")?)?;
    let content = required_string(arguments, "content")?;
    let _lock = locking::acquire(&path, cancellation)?;
    // A write may replace non-text data; inability to read it cannot reject
    // an operation that was previously allowed.
    let existed = fs::metadata(&path).is_ok();
    let previous = previous_text(&path, content.len());
    let identical = if content.len() > MAX_DIFF_BYTES {
        matches_large_file(&path, content, cancellation)?
    } else {
        previous.as_ref().and_then(Option::as_deref) == Some(content)
    };
    check_cancelled(cancellation)?;
    if identical && fs::metadata(&path).is_ok_and(|metadata| !metadata.permissions().readonly()) {
        return Ok((write_receipt("unchanged", content.len() as u64), None));
    }
    if let Err(error) = replace_file(&path, None, content, cancellation) {
        return Ok((failed(error), None));
    }
    let change =
        previous.and_then(|old| crate::file_change::Change::between(old.as_deref(), content));
    let status = if existed { "replaced" } else { "created" };
    Ok((write_receipt(status, content.len() as u64), change))
}

#[cfg(test)]
pub(super) fn edit(root: &Path, arguments: &Value) -> Result<Value, String> {
    edit_with_change(root, arguments, &Cancellation::default()).map(|(result, _)| result)
}

#[cfg(test)]
fn edit_with_change(
    root: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<(Value, Option<crate::file_change::Change>), String> {
    edit_with_diagnostics(root, arguments, cancellation, &Redactor::empty())
}

pub(super) fn edit_with_diagnostics(
    root: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<(Value, Option<crate::file_change::Change>), String> {
    check_cancelled(cancellation)?;
    let path = existing_path(root, required_string(arguments, "path")?)?;
    let edits = edit_steps(arguments)?;
    let _lock = locking::acquire(&path, cancellation)?;
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_DIFF_BYTES as u64) {
        return streaming::edit(&path, &edits, cancellation, redactor);
    }
    let content = read_text(&path, cancellation)?;
    let mut updated = content.clone();
    for (index, (old, new)) in edits.iter().enumerate() {
        check_cancelled(cancellation)?;
        let Some(position) = updated.find(old) else {
            return Ok((
                mismatch::bounded(
                    &content,
                    &edit_mismatch_error(
                        index,
                        "old text was not found",
                        "use exact current text from the supplied file context or read the file",
                    ),
                    8192,
                    &redactor.byte_patterns(),
                ),
                None,
            ));
        };
        // Include overlapping matches, which are ambiguous too.
        let next = position + updated[position..].chars().next().unwrap().len_utf8();
        if let Some(second) = updated[next..].find(old).map(|found| next + found) {
            let patterns = redactor.byte_patterns();
            let mut result = mismatch::bounded(
                &content,
                &edit_mismatch_error(
                    index,
                    "old text occurs more than once",
                    "include more exact surrounding text from the supplied file context or read the file",
                ),
                if content.len() <= 4096 { 8192 } else { 1024 },
                &patterns,
            );
            mismatch::matches(
                &mut result,
                if index == 0 { "original" } else { "staged" },
                updated.len() as u64,
                [position as u64, second as u64],
                old.len(),
                &patterns,
                |start, size| Ok(updated.as_bytes()[start as usize..start as usize + size].to_vec()),
            )?;
            return Ok((result, None));
        }
        updated.replace_range(position..position + old.len(), new);
    }
    if updated == content {
        return Ok((edit_receipt("unchanged", 0), None));
    }
    if let Err(error) = replace_file(&path, Some(&content), &updated, cancellation) {
        return Ok((failed(error), None));
    }
    let change = crate::file_change::Change::between(Some(&content), &updated);
    Ok((edit_receipt("edited", edits.len()), change))
}

fn edit_mismatch_error(index: usize, reason: &str, initial_advice: &str) -> String {
    if index == 0 {
        format!("edit 1: {reason}; {initial_advice}")
    } else {
        format!(
            "edit {}: {reason}; matching uses content staged by preceding edits; no edits were saved, and current_content comes from the unchanged original file",
            index + 1
        )
    }
}

fn write_receipt(status: &str, bytes: u64) -> Value {
    Value::object([
        ("status", Value::string(status)),
        ("bytes", Value::number(bytes)),
    ])
}

fn edit_receipt(status: &str, applied: usize) -> Value {
    Value::object([
        ("status", Value::string(status)),
        ("applied", Value::number(applied)),
    ])
}

fn failed(error: String) -> Value {
    Value::object([("error", Value::string(error))])
}

// Beyond the diff budget, compare in bounded chunks without keeping a second copy.
fn matches_large_file(
    path: &Path,
    content: &str,
    cancellation: &Cancellation,
) -> Result<bool, String> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == content.len() as u64)
        || content.contains('\0')
    {
        return Ok(false);
    }
    let Ok(mut file) = fs::File::open(path) else {
        return Ok(false);
    };
    let mut buffer = [0; 64 * 1024];
    for chunk in content.as_bytes().chunks(buffer.len()) {
        check_cancelled(cancellation)?;
        let block = &mut buffer[..chunk.len()];
        if file.read_exact(block).is_err() || block != chunk {
            return Ok(false);
        }
    }
    Ok(matches!(file.read(&mut buffer[..1]), Ok(0)))
}

fn previous_text(path: &Path, updated_bytes: usize) -> Option<Option<String>> {
    if updated_bytes > MAX_DIFF_BYTES {
        return None;
    }
    match fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(None),
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_DIFF_BYTES as u64 => {}
        _ => return None,
    }
    let mut previous = String::new();
    // Bound the read too: another writer may grow the file after metadata.
    fs::File::open(path)
        .ok()?
        .take(MAX_DIFF_BYTES as u64 + 1)
        .read_to_string(&mut previous)
        .ok()?;
    (previous.len() <= MAX_DIFF_BYTES && !previous.contains('\0')).then_some(Some(previous))
}

pub(super) fn existing_path(root: &Path, value: &str) -> Result<PathBuf, String> {
    if crate::output::is_reference(value) {
        return Err("Saved tool output is read-only".into());
    }
    let path = fs::canonicalize(root.join(value))
        .map_err(|error| format!("Could not resolve path {value:?}: {error}"))?;
    check_path(root, path)
}

pub(super) fn writable_path(root: &Path, value: &str) -> Result<PathBuf, String> {
    if crate::output::is_reference(value) {
        return Err("Saved tool output is read-only".into());
    }
    let path = root.join(value);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() && fs::metadata(&path).is_err() {
                return Err(format!(
                    "Could not resolve path {value:?}: target is a broken symlink"
                ));
            }
            existing_path(root, value)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or("The path must name a file")?;
            let parent = path
                .parent()
                .ok_or("The path must have a parent directory")?;
            let parent = resolve_directory(parent)
                .map_err(|error| format!("Could not resolve the parent directory: {error}"))?;
            check_path(root, parent.join(name))
        }
        Err(error) => Err(format!("Could not inspect path: {error}")),
    }
}

/// Where a directory is or would be created: its nearest existing ancestor,
/// resolved through links, then the missing names. A broken link, or `..` after
/// a missing name, has no answer until something exists there. A folder that a
/// concurrent write creates meanwhile is no link, and its name is the same.
pub(super) fn resolve_directory(path: &Path) -> Result<PathBuf, String> {
    let mut missing = Vec::new();
    let mut next = path;
    let mut resolved = loop {
        match fs::canonicalize(next) {
            Ok(resolved) => break resolved,
            Err(error)
                if error.kind() != std::io::ErrorKind::NotFound
                    || fs::symlink_metadata(next)
                        .is_ok_and(|entry| entry.file_type().is_symlink()) =>
            {
                return Err(error.to_string());
            }
            Err(_) => {}
        }
        let unresolved = || format!("no existing folder above {}", next.display());
        missing.push(next.file_name().ok_or_else(unresolved)?);
        next = next.parent().ok_or_else(unresolved)?;
    };
    resolved.extend(missing.iter().rev());
    Ok(resolved)
}

fn check_path(root: &Path, path: PathBuf) -> Result<PathBuf, String> {
    if !path.starts_with(root) {
        return Err("File tools are restricted to the working directory".into());
    }
    Ok(path)
}

fn read_text(path: &Path, cancellation: &Cancellation) -> Result<String, String> {
    if !fs::metadata(path)
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("The path must refer to a regular file".into());
    }
    let mut file = fs::File::open(path).map_err(|error| format!("Could not open file: {error}"))?;
    let mut bytes = Vec::new();
    let mut block = [0; 64 * 1024];
    loop {
        check_cancelled(cancellation)?;
        let count = file
            .read(&mut block)
            .map_err(|error| format!("Could not read file: {error}"))?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&block[..count]);
    }
    let text = String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".to_string())?;
    if text.contains('\0') {
        return Err("File contains binary data".into());
    }
    Ok(text)
}

fn replace_file(
    path: &Path,
    expected: Option<&str>,
    content: &str,
    cancellation: &Cancellation,
) -> Result<(), String> {
    check_cancelled(cancellation)?;
    if content.contains('\0') {
        return Err("File content must be UTF-8 text without NUL bytes".into());
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Some(metadata),
        Ok(_) => return Err("The path must refer to a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Could not inspect file: {error}")),
    };
    if metadata
        .as_ref()
        .is_some_and(|metadata| metadata.permissions().readonly())
    {
        return Err("File is read-only; its content was not changed".into());
    }
    if metadata.is_none()
        && let Some(parent) = path.parent()
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create the parent directory: {error}"))?;
    }
    let mut stage = staging::StagedFile::create(path, metadata.is_some(), content.len() as u64)
        .map_err(|error| format!("Could not create temporary file: {error}"))?;
    let result = (|| -> Result<(), String> {
        #[cfg(not(windows))]
        if let Some(metadata) = metadata {
            stage
                .set_permissions(metadata.permissions())
                .map_err(|error| error.to_string())?;
        }
        for block in content.as_bytes().chunks(64 * 1024) {
            check_cancelled(cancellation)?;
            stage.write_all(block).map_err(|error| error.to_string())?;
        }
        check_cancelled(cancellation)?;
        stage.sync_all().map_err(|error| error.to_string())?;
        check_cancelled(cancellation)?;
        if let Some(expected) = expected
            && read_text(path, cancellation)? != expected
        {
            return Err(
                "The file changed while the edit was being prepared; read it and retry".into(),
            );
        }
        stage.commit().map_err(|error| error.to_string())
    })();
    result.map_err(|error| format!("Could not replace file: {error}"))
}

fn check_cancelled(cancellation: &Cancellation) -> Result<(), String> {
    if cancellation.requested() {
        Err("Operation cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod tests;
