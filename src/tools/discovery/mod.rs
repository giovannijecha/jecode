//! Native workspace listing and literal text search.
use crate::{cancel::Cancellation, json::Value};
use std::path::Path;

pub(crate) mod page;
mod schema;
mod search;
mod text;
pub(crate) mod walk;

use page::Page;
pub(super) use schema::definitions;
use walk::{ReferenceKind, Walk};

/// `search` on a saved command stream that the output store resolved.
pub(super) fn search_output(
    reference: &str,
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    search::reference(
        reference,
        path,
        ReferenceKind::Output,
        arguments,
        cancellation,
    )
}

/// `search` on a temporary reference resolved through `read`'s file boundary.
pub(super) fn search_temporary(
    reference: &str,
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    search::reference(
        reference,
        path,
        ReferenceKind::Temporary,
        arguments,
        cancellation,
    )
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
    if name == "search" {
        return search::execute(root, outside, arguments, cancellation);
    }
    let recursive = boolean(arguments, "recursive", false)?;
    let mut walk = Walk::new(root, arguments, recursive, false, cancellation)?
        .with_exclusions(arguments)?
        .shallower_first()
        .with_absolute_results(outside);
    let mut page = Page::new(arguments, 200, 2000)?;
    while let Some(entry) = walk.next()? {
        if !walk.selected(&entry)? {
            continue;
        }
        let value = Value::object([
            ("path", Value::string(walk.result_path(&entry.relative))),
            ("type", Value::string(entry.kind)),
            ("depth", Value::number(entry.depth)),
            (
                "size",
                if entry.kind == "file" {
                    Value::number(entry.size)
                } else {
                    Value::Null
                },
            ),
        ]);
        if !page.offer(value)? {
            break;
        }
    }
    page.finish("entries", &walk, [])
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
mod output_tests;
#[cfg(test)]
mod regression_tests;
#[cfg(test)]
mod temporary_tests;
#[cfg(test)]
mod tests;
