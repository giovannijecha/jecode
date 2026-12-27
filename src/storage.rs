//! Shared leaf primitives for Jecode's on-disk storage: home discovery,
//! unique time-ordered identifiers, and session tree layout names.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Names of the session storage tree, kept in one place:
///
/// ```text
/// <home>/sessions/<project-hash>/
///   attachments/
///   <session-id>/
///     session.jsonl  session.lock  summary.json
///     outputs/  tmp/  collaboration/
/// ```
///
/// A collaborator's own home, `collaboration/child-home`, repeats this tree.
pub(crate) mod layout {
    pub(crate) const SESSIONS: &str = "sessions";
    pub(crate) const ATTACHMENTS: &str = "attachments";
    pub(crate) const JOURNAL: &str = "session.jsonl";
    pub(crate) const LOCK: &str = "session.lock";
    pub(crate) const SUMMARY: &str = "summary.json";
    pub(crate) const OUTPUTS: &str = "outputs";
    pub(crate) const TEMPORARY: &str = "tmp";
    pub(crate) const COLLABORATION: &str = "collaboration";
    pub(crate) const CHILD_HOME: &str = "child-home";

    /// Whether `name` is a project bucket's name.
    pub(crate) fn bucket_name(name: &str) -> bool {
        name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(crate) fn identifier() -> String {
    format!(
        "{}-{}-{}",
        now(),
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

/// The three numeric components written by `identifier`, not just a safe path component.
pub(crate) fn generated_id(value: &str) -> bool {
    let mut parts = value.split('-');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    }) && parts.next().is_none()
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

pub(crate) fn home_dir() -> Result<PathBuf, String> {
    let home_variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    resolve_home_dir(
        std::env::var_os("JECODE_HOME").map(PathBuf::from),
        std::env::var_os(home_variable).map(PathBuf::from),
    )
}

pub(crate) fn resolve_home_dir(
    override_path: Option<PathBuf>,
    user_home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let path = match override_path {
        Some(path) => path,
        None => user_home
            .ok_or("Could not locate your home directory; set JECODE_HOME to an absolute configuration directory")?
            .join(".jecode"),
    };
    if !path.is_absolute() {
        return Err("The Jecode configuration directory must be an absolute path".into());
    }
    Ok(path)
}
