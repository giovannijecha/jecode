//! Native directory listing and literal text search.
use crate::{cancel::Cancellation, json::Value};
use std::path::{Path, PathBuf};

mod page;
mod pinned;
mod schema;
mod search;
mod text;
pub(crate) mod walk;

use page::Page;
pub(super) use schema::definitions;
use walk::{Source, Walk};

/// `search` on a saved command stream that the output store resolved.
pub(super) fn search_output(
    reference: &str,
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    search::run(arguments, cancellation, || {
        Walk::start(
            Path::new(""),
            path.to_path_buf(),
            Source::Output(reference),
            arguments,
            false,
            cancellation,
        )
    })
}

/// Resolved inside the session area, or a single file shared by another agent.
pub(super) fn temporary(
    root: &Path,
    path: PathBuf,
    file: Option<&str>,
    name: &str,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    discover(name, arguments, cancellation, |recursive| {
        let source = file.map_or(Source::Temporary, Source::TemporaryFile);
        Walk::start(root, path, source, arguments, recursive, cancellation)
    })
}

#[cfg(test)]
fn execute(
    root: &Path,
    name: &str,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    execute_at(root, false, name, arguments, cancellation)
}

pub(super) fn execute_at(
    root: &Path,
    outside: bool,
    name: &str,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    discover(name, arguments, cancellation, |recursive| {
        Walk::new(root, arguments, recursive, name == "search", cancellation)
            .map(|walk| walk.with_absolute_results(outside))
    })
}

fn discover<'a>(
    name: &str,
    arguments: &Value,
    cancellation: &Cancellation,
    walk: impl FnOnce(bool) -> Result<Walk<'a>, String>,
) -> Result<Value, String> {
    if name == "search" {
        return search::run(arguments, cancellation, || walk(true));
    }
    let recursive = boolean(arguments, "recursive", false)?;
    let mut walk = walk(recursive)?
        .with_exclusions(arguments)?
        .shallower_first();
    let mut page = Page::new(arguments, 200, 2000, &walk)?;
    while let Some(entry) = walk.next()? {
        if !walk.selected(&entry)? {
            continue;
        }
        let mut fields = std::collections::BTreeMap::from([
            (
                "path".into(),
                Value::string(walk.result_path(&entry.relative)),
            ),
            ("type".into(), Value::string(entry.kind)),
        ]);
        if entry.depth != 1 {
            fields.insert("depth".into(), Value::number(entry.depth));
        }
        if entry.kind == "file" {
            fields.insert("size".into(), Value::number(entry.size));
        }
        if !page.offer(Value::Object(fields)) {
            break;
        }
    }
    page.finish(walk, None)
}

fn boolean(arguments: &Value, name: &str, default: bool) -> Result<bool, String> {
    match arguments.get(name) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(format!("{name} must be a boolean")),
    }
}

fn string<'a>(arguments: &'a Value, name: &str, default: &'a str) -> Result<&'a str, String> {
    match arguments.get(name) {
        None => Ok(default),
        Some(Value::String(value)) => Ok(value),
        _ => Err(format!("{name} must be a string")),
    }
}

#[cfg(test)]
mod block_tests;
#[cfg(test)]
mod output_tests;
#[cfg(test)]
mod regression_tests;
#[cfg(test)]
mod temporary_tests;
#[cfg(test)]
mod tests;
