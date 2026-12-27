//! Names of the session storage tree, kept in one place:
//!
//! ```text
//! <home>/sessions/<project-hash>/
//!   attachments/
//!   <session-id>/
//!     session.jsonl  session.lock  summary.json
//!     outputs/  tmp/  collaboration/
//! ```
//!
//! A collaborator's own home, `collaboration/child-home`, repeats this tree.

use std::path::{Path, PathBuf};

pub(crate) use crate::storage::layout::{
    ATTACHMENTS, CHILD_HOME, COLLABORATION, JOURNAL, LOCK, OUTPUTS, SESSIONS, SUMMARY, TEMPORARY,
};

/// The folder holding the sessions of the canonical project `directory`.
pub(super) fn bucket(home: &Path, directory: &Path) -> PathBuf {
    // A stable owned bucket calculation avoids path-length dependent names.
    // The canonical directory in each document is the authoritative scope.
    let key = super::directory_key(directory)
        .bytes()
        .fold(0u128, |key, byte| {
            key.wrapping_mul(257).wrapping_add(u128::from(byte) + 1)
        });
    home.join(SESSIONS).join(format!("{key:032x}"))
}
