//! What a call would access, for the conversation's permission level. Paths
//! resolve as the tools resolve them; a path the tool will reject anyway is
//! treated as inside, so the tool reports its own error.

use super::{Tools, attachment, edit, exec, files};
use crate::json::{self, Value};
use crate::permissions::{Access, Kind, plain};
use std::fs;
use std::path::{Path, PathBuf};

impl Tools {
    /// `None` for calls the levels do not govern: ordinary web retrieval,
    /// process observation, read-only agent actions, the plan and questions.
    /// Browser control has a separate Full-only gate in `Agent::permit`.
    pub fn access(&self, name: &str, arguments: &str) -> Option<Access> {
        let arguments = json::parse(arguments).ok()?;
        let text = |key| arguments.get(key).and_then(Value::as_str);
        match name {
            "read" if arguments.get("paths").is_some() => Some(self.reads_access(&arguments)),
            "read" => self.file_access(Kind::Reads, text("path")?, false),
            "list" | "search" => self.file_access(Kind::Reads, text("path").unwrap_or("."), true),
            "edit" if edit::several(&arguments) => self.edits_access(&arguments),
            "write" | "edit" => self.file_access(Kind::Edits, text("path")?, false),
            "agent" if text("action") == Some("integrate") => {
                Some(self.inside(Kind::Edits, "collaborator integration".into()))
            }
            "agent" if text("action") == Some("create") && creates_isolated(&arguments) => {
                Some(self.inside(Kind::Edits, "isolated collaborator copy".into()))
            }
            "agent" if text("action") == Some("close") => {
                Some(self.inside(Kind::Edits, "collaborator copy removal".into()))
            }
            "process" if text("action") == Some("write") => Some(self.inside(
                Kind::Runs,
                format!("process {} input", text("process_id").unwrap_or("unknown")),
            )),
            "web" if matches!(text("action"), Some("fetch" | "download")) => {
                let method = text("method").unwrap_or(if arguments.get("body").is_some() {
                    "POST"
                } else {
                    "GET"
                });
                (!matches!(method, "GET" | "HEAD") || arguments.get("body").is_some())
                    .then(|| self.inside(Kind::Edits, format!("HTTP {method} request")))
            }
            "bash" => Some(self.inside(Kind::Runs, text("command")?.to_owned())),
            "exec" => {
                let cwd = exec::working_directory(&self.root, &arguments).ok()?;
                let command = std::iter::once(text("executable")?)
                    .chain(
                        arguments
                            .get("args")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    )
                    .collect::<Vec<_>>()
                    .join(" ");
                let outside = !cwd.starts_with(&self.root);
                let identity = outside
                    .then(|| exact_command_identity(&arguments))
                    .transpose()
                    .ok()?;
                Some(Access {
                    kind: Kind::Runs,
                    target: command,
                    place: outside.then(|| plain(&cwd)),
                    outside,
                    base: None,
                    identity,
                    members: Vec::new(),
                })
            }
            _ => None,
        }
    }

    /// Why an exec call has no assessable access: its own argument error, so
    /// the model can correct it.
    pub fn exec_refusal(&self, arguments: &str) -> String {
        let error = json::parse(arguments)
            .and_then(|arguments| {
                exec::working_directory(&self.root, &arguments)?;
                exact_command_identity(&arguments)
            })
            .err();
        match error {
            Some(error) => format!("{error}; nothing ran"),
            None => "Could not verify exec permission; nothing ran".into(),
        }
    }

    /// The approved outside target as the tool must see it: its base and the
    /// path relative to that base, so a relative argument cannot re-resolve
    /// against the new root.
    pub(super) fn rebase(&self, base: &Path, arguments: &Value) -> Value {
        let mut arguments = arguments.clone();
        let relative = arguments
            .get("path")
            .and_then(Value::as_str)
            .and_then(|path| resolve(&self.root.join(path)))
            .and_then(|resolved| {
                let relative = resolved.strip_prefix(base).ok()?;
                Some(if relative.as_os_str().is_empty() {
                    ".".to_owned()
                } else {
                    relative.to_string_lossy().into_owned()
                })
            });
        if let (Some(relative), Value::Object(fields)) = (relative, &mut arguments) {
            fields.insert("path".into(), Value::string(relative));
        }
        arguments
    }

    fn inside(&self, kind: Kind, target: String) -> Access {
        Access {
            kind,
            target,
            place: None,
            outside: false,
            base: None,
            identity: None,
            members: Vec::new(),
        }
    }

    /// One permission decision covers a batch; each slot keeps its own base
    /// for execution and its own grant if it resolves outside the workspace.
    /// Invalid slots stay aligned with the batch's per-file errors.
    fn reads_access(&self, arguments: &Value) -> Access {
        if arguments.get("path").is_some() || super::parallel(arguments).is_err() {
            return self.inside(Kind::Reads, "several files".into());
        }
        let Some(paths) = arguments.get("paths").and_then(Value::as_array) else {
            return self.inside(Kind::Reads, "several files".into());
        };
        let members: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                path.as_str()
                    .and_then(|path| self.file_access(Kind::Reads, path, false))
                    .unwrap_or_else(|| {
                        self.inside(Kind::Reads, format!("invalid path at index {index}"))
                    })
            })
            .collect();
        Access {
            kind: Kind::Reads,
            target: if members.is_empty() {
                "several files".into()
            } else {
                members
                    .iter()
                    .map(|access| access.target.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            place: None,
            outside: members.iter().any(|access| access.outside),
            base: None,
            identity: None,
            members,
        }
    }

    /// One access for a multi-file edit that names every file, so one
    /// request or refusal covers the whole call; it is outside when any file
    /// is. Session temporary files are not governed, and a malformed call
    /// edits nothing, so it runs to report its own error.
    fn edits_access(&self, arguments: &Value) -> Option<Access> {
        let files = edit::files(arguments).ok()??;
        let members: Vec<_> = files
            .iter()
            .filter_map(|(path, _)| self.file_access(Kind::Edits, path, false))
            .collect();
        (!members.is_empty()).then(|| Access {
            kind: Kind::Edits,
            target: members
                .iter()
                .map(|access| access.target.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            place: None,
            outside: members.iter().any(|access| access.outside),
            base: None,
            identity: None,
            members,
        })
    }

    /// Jecode's own areas: references, session history and temporary
    /// storage. Their tools check them; edits there change no project.
    pub(super) fn own_area(&self, path: &str) -> bool {
        path.starts_with("tmp:")
            || self
                .temporary
                .as_ref()
                .is_some_and(|area| area.relative_path(path).is_some())
            || ["history:", "skill:"].iter().any(|p| path.starts_with(p))
            || attachment::is_reference(path)
            || crate::output::is_reference(path)
    }

    pub(super) fn file_access(&self, kind: Kind, path: &str, directory: bool) -> Option<Access> {
        if self.own_area(path) {
            return (kind == Kind::Reads).then(|| self.inside(kind, path.to_owned()));
        }
        let Some(resolved) = resolve(&self.root.join(path)) else {
            return Some(self.inside(kind, path.to_owned()));
        };
        let outside = !resolved.starts_with(&self.root);
        let base = outside.then(|| {
            if directory && resolved.is_dir() {
                resolved.clone()
            } else {
                resolved
                    .parent()
                    .map_or_else(|| resolved.clone(), Path::to_path_buf)
            }
        });
        Some(Access {
            kind,
            target: plain(&resolved),
            place: None,
            outside,
            base,
            identity: None,
            members: Vec::new(),
        })
    }
}

fn exact_command_identity(arguments: &Value) -> Result<String, String> {
    let value = Value::object([
        (
            "executable",
            arguments.get("executable").cloned().unwrap_or(Value::Null),
        ),
        (
            "args",
            arguments.get("args").cloned().unwrap_or(Value::Null),
        ),
        ("env", arguments.get("env").cloned().unwrap_or(Value::Null)),
        (
            "stdin",
            arguments.get("stdin").cloned().unwrap_or(Value::Null),
        ),
        ("tty", arguments.get("tty").cloned().unwrap_or(Value::Null)),
    ]);
    crate::permissions::identity::sha256_hex(value.encode().as_bytes())
}

fn creates_isolated(arguments: &Value) -> bool {
    arguments
        .get("tasks")
        .and_then(Value::as_array)
        .is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task.get("workspace").and_then(Value::as_str) == Some("isolated"))
        })
}

/// The canonical path, or where a new file and its missing parents would go.
pub(super) fn resolve(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().or_else(|| {
        let parent = files::resolve_directory(path.parent()?).ok()?;
        Some(parent.join(path.file_name()?))
    })
}

#[cfg(test)]
mod tests;
