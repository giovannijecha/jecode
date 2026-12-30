mod codes;
mod context;
mod delete;
mod document;
mod handle;
mod journal;
mod modes;
mod records;
mod storage;
mod summary;

pub(crate) use crate::storage::layout;

pub(crate) use codes::{date_time, label, valid_selector};
pub(crate) use delete::DeleteReport;
pub use document::Draft;
pub use document::{Document, Input, Pending};
pub use handle::{Handle, Stage};
pub use modes::Modes;
pub use records::Record;
pub use storage::{Store, Summary};
pub(crate) use summary::masked_preview;

use std::path::{Path, PathBuf};

pub(crate) use crate::storage::{generated_id, identifier, now, valid_id};

/// Why a saved session from another Jecode version cannot be opened.
pub(crate) const UNSUPPORTED: &str = "Unsupported session format or version; file left unchanged";

fn canonical(path: &Path) -> Result<PathBuf, String> {
    let path = std::fs::canonicalize(path)
        .map_err(|error| format!("Could not resolve session directory: {error}"))?;
    if !path.is_dir() {
        return Err("Session directory must be a directory".into());
    }
    Ok(path)
}

fn directory_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Compares a stored canonical working directory against the current canonical
/// working directory without re-resolving the stored path through later links.
fn same_directory(saved: &Path, current: &Path) -> bool {
    let current = canonical(current).map_or_else(|_| directory_key(current), |c| directory_key(&c));
    directory_key(saved) == current
}

#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod journal_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(all(test, windows))]
mod measurement_tests;
#[cfg(test)]
mod read_batch_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tool_batch_tests;
