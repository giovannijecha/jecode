//! Read-only access to tmp: files across one conversation's agents. A file missing from
//! the agent's own area is read from the agents above it or, for a main agent,
//! from its collaborators; `tmp:<agent>:path` names one collaborator. Writes
//! and edits stay in the agent's own area.

use super::{Tools, discovery, files};
use crate::{cancel::Cancellation, json::Value};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Read-only lookup into sibling collaborators' temporary areas.
pub(crate) trait TemporaryLookup: Send + Sync {
    fn temporary_files(
        &self,
        agent: Option<&str>,
        alias: &str,
    ) -> Result<Vec<(String, PathBuf, PathBuf)>, String>;
}

struct NoCollaborators;

impl TemporaryLookup for NoCollaborators {
    fn temporary_files(
        &self,
        _agent: Option<&str>,
        _alias: &str,
    ) -> Result<Vec<(String, PathBuf, PathBuf)>, String> {
        Ok(Vec::new())
    }
}

pub(super) fn no_collaborators() -> Arc<dyn TemporaryLookup> {
    Arc::new(NoCollaborators)
}

impl Tools {
    /// A temporary reference or an absolute path recognized in our own area.
    pub(super) fn temporary_alias<'a>(&self, path: &'a str) -> Option<Cow<'a, str>> {
        path.strip_prefix("tmp:")
            .map(Cow::Borrowed)
            .or_else(|| self.temporary.as_ref()?.relative_path(path).map(Cow::Owned))
    }

    pub(super) fn read_arguments<'a>(
        &self,
        arguments: &'a Value,
    ) -> Result<(PathBuf, Cow<'a, Value>), String> {
        let error = match self.file_arguments(arguments, false) {
            Err(error) => error,
            found => return found,
        };
        let reference = super::required_string(arguments, "path")?;
        let (root, path) = self.shared_temporary(reference, error)?;
        Ok((root, Cow::Owned(located(arguments, &path))))
    }

    /// Only a successful lookup in our own area can authorize a directory walk.
    /// A fallback, even when it resolves to a directory, stays a single file.
    pub(super) fn discover_temporary(
        &self,
        name: &str,
        reference: &str,
        alias: &str,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        let own = self.temporary().and_then(|area| {
            if alias.is_empty() {
                let root = area.ensure()?;
                Ok((root.clone(), root))
            } else {
                area.file(alias, false)
            }
        });
        let directory_allowed = own.is_ok();
        let (root, path) = match own {
            Err(error) if name == "search" && !alias.is_empty() => {
                self.shared_temporary(reference, error)?
            }
            result => result?,
        };
        let path = files::existing_path(&root, path.to_str().ok_or("Path is not UTF-8")?)?;
        let file = if directory_allowed && path.is_dir() {
            None
        } else if name == "list" {
            return Err("list needs a directory; use read or search on a temporary file".into());
        } else {
            Some(reference)
        };
        discovery::temporary(
            &root,
            path,
            file,
            name,
            arguments,
            cancellation,
            &self.outputs.redactor(),
        )
    }

    fn shared_temporary(
        &self,
        reference: &str,
        error: String,
    ) -> Result<(PathBuf, PathBuf), String> {
        let Some(alias) = reference.strip_prefix("tmp:") else {
            return Err(error);
        };
        if let Some((agent, file)) = collaborator(alias) {
            let (_, root, path) = self
                .collaborators
                .temporary_files(Some(agent), file)?
                .into_iter()
                .next()
                .ok_or_else(|| format!("No agent {agent} of this conversation has tmp:{file}"))?;
            return Ok((root, path));
        }
        if let Some((root, path)) = self
            .inherited_temporary
            .iter()
            .find_map(|area| area.existing(alias))
        {
            return Ok((root, path));
        }
        match self.collaborators.temporary_files(None, alias)?.as_slice() {
            [] => Err(error),
            [(_, root, path)] => Ok((root.clone(), path.clone())),
            found => {
                let agents: Vec<_> = found.iter().map(|(agent, ..)| agent.as_str()).collect();
                Err(format!(
                    "tmp:{alias} is not in your temporary area but in those of agents {}; read one as tmp:{}:{alias}",
                    agents.join(", "),
                    agents[0]
                ))
            }
        }
    }
}

/// Writes and edits never reach a collaborator's area.
pub(super) fn own(path: &str) -> Result<(), String> {
    match path.strip_prefix("tmp:").and_then(collaborator) {
        Some((_, file)) => Err(format!(
            "{path} is a collaborator's temporary file and read-only; write tmp:{file} in your own area"
        )),
        None => Ok(()),
    }
}

/// The collaborator and its file named by a `tmp:<agent>:path` alias.
fn collaborator(alias: &str) -> Option<(&str, &str)> {
    let (agent, file) = alias.split_once(':')?;
    let number = agent.strip_prefix('a')?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some((agent, file))
}

pub(super) fn located(arguments: &Value, path: &Path) -> Value {
    let mut arguments = arguments.clone();
    if let Value::Object(fields) = &mut arguments {
        fields.insert("path".into(), Value::string(path.to_string_lossy()));
    }
    arguments
}
