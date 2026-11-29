//! Project rules from `AGENTS.md` files. Files in the working directory and
//! the directories enclosing it always apply; a file below it joins once the
//! conversation names a path in its directory. Unrelated branches stay out.

use super::Agent;
use crate::json::Value;
use crate::references::Sigil;
use sources::FILE_NAME;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod sources;

const ORDER: &str = "Files are listed from the outermost directory inward; each applies within its directory scope. Where two conflict for a path, the file nearer to that path takes precedence, and compatible rules from enclosing files still apply. A file in another directory below the working directory joins a later snapshot once the conversation names a path there.";

fn append_section(instructions: &mut String, source: &str, scope: &str, body: Result<&str, &str>) {
    if instructions.is_empty() {
        instructions.push_str(ORDER);
    }
    write!(
        instructions,
        "\n\nSource: {source}\nDirectory scope: {scope}\n\n"
    )
    .unwrap();
    match body {
        Ok(text) => instructions.push_str(text),
        Err(reason) => write!(
            instructions,
            "Not loaded: {reason}. Read this file before working in its scope."
        )
        .unwrap(),
    }
}

/// Which files apply, derived from the filesystem and the conversation.
#[derive(Default)]
pub(super) struct Scope {
    /// Paths below the working directory named by the conversation, including
    /// paths that currently do not exist.
    addresses: BTreeSet<PathBuf>,
    /// Directories that have entered scope this turn.
    directories: BTreeSet<PathBuf>,
    /// Messages already searched for named paths.
    scanned: usize,
    /// This turn's reads by directory, so a file stays as read until the turn ends.
    files: BTreeMap<PathBuf, Result<Option<String>, String>>,
    /// An isolated copy reads enclosing rules from the original project.
    inherited_root: Option<PathBuf>,
}

impl Scope {
    pub(super) fn reset(&mut self) {
        self.addresses.clear();
        self.directories.clear();
        self.scanned = 0;
        self.files.clear();
    }

    pub(super) fn inherit_ancestors_from(&mut self, root: &Path) {
        self.inherited_root = Some(root.to_path_buf());
    }

    fn file(&mut self, allowed: &Path, directory: &Path) -> &Result<Option<String>, String> {
        self.files
            .entry(directory.to_path_buf())
            .or_insert_with(|| sources::read(allowed, &directory.join(FILE_NAME)))
    }
}

impl Agent {
    /// At the start of a turn every applicable file is read again.
    pub(super) fn refresh_project_instructions(&mut self) -> Result<(), String> {
        let paths = self.new_addresses();
        let root = self.tools.root();
        let scope = &mut self.instruction_scope;
        scope.addresses.extend(paths);
        scope.directories = scope
            .addresses
            .iter()
            .flat_map(|path| sources::chain(root, path))
            .collect();
        scope.files.clear();
        let instructions = self.load_project_instructions()?;
        self.set_project_instructions(instructions);
        Ok(())
    }

    /// Before each request, files for directories named since the previous
    /// one join; files already read this turn stay as they were read.
    pub(super) fn extend_project_instructions(&mut self) -> Result<(), String> {
        let previous = self.instruction_scope.directories.len();
        let paths = self.new_addresses();
        let root = self.tools.root();
        let scope = &mut self.instruction_scope;
        let reset = scope.directories.len() != previous;
        scope
            .directories
            .extend(paths.iter().flat_map(|path| sources::chain(root, path)));
        scope.addresses.extend(paths);
        if reset || scope.directories.len() != previous {
            let instructions = self.load_project_instructions()?;
            self.set_project_instructions(instructions);
        }
        Ok(())
    }

    fn set_project_instructions(&mut self, instructions: String) {
        // Comparing before redaction also catches edits between two
        // differently masked secrets.
        if instructions != self.project_instructions {
            self.project_instructions = instructions;
            // The measured request carried different instructions. Keep its
            // conservative density and learned context ceiling.
            self.context.clear_measurement();
        }
    }

    /// Collects addresses named by messages added since the last search.
    /// Original messages survive compaction and resume, so the scope follows
    /// the conversation without separate saved state.
    fn new_addresses(&mut self) -> Vec<PathBuf> {
        let messages = self.messages.lock().unwrap();
        let scope = &mut self.instruction_scope;
        if messages.len() < scope.scanned {
            scope.reset();
        }
        let mut paths = Vec::new();
        for message in &messages[scope.scanned..] {
            match message.get("role").and_then(Value::as_str) {
                Some("user") => {
                    let text = message.get("content").and_then(Value::as_str);
                    let tokens = text.map(crate::references::tokens).unwrap_or_default();
                    for token in tokens {
                        if token.sigil == Sigil::File {
                            paths.extend(self.tools.addressed_path(&token.value));
                        }
                    }
                }
                Some("assistant") => {
                    let calls = message.get("tool_calls").and_then(Value::as_array);
                    for call in calls.into_iter().flatten() {
                        let name = call.get("name").and_then(Value::as_str);
                        let arguments = call.get("arguments").and_then(Value::as_str);
                        if let (Some(name), Some(arguments)) = (name, arguments) {
                            paths.extend(self.tools.addressed_paths(name, arguments));
                        }
                    }
                }
                _ => {}
            }
        }
        scope.scanned = messages.len();
        paths
    }

    /// Invalid enclosing and working-directory files stop the request.
    /// A descendant file that cannot be read is listed with the reason.
    fn load_project_instructions(&mut self) -> Result<String, String> {
        let root = self.tools.root();
        let scope = &mut self.instruction_scope;
        let ancestors = sources::ancestors(scope.inherited_root.as_deref().unwrap_or(root));
        let inherited = scope.inherited_root.is_some();
        let mut instructions = String::new();
        for (index, directory) in ancestors.iter().enumerate() {
            if let Some(text) = scope
                .file(directory, directory)
                .as_ref()
                .map_err(String::clone)?
            {
                let source = if inherited {
                    crate::permissions::plain(&directory.join(FILE_NAME))
                } else {
                    format!("{}{FILE_NAME}", "../".repeat(ancestors.len() - index))
                };
                append_section(
                    &mut instructions,
                    &source,
                    "the entire project tree, from an enclosing directory",
                    Ok(text),
                );
            }
        }
        if let Some(text) = scope.file(root, root).as_ref().map_err(String::clone)? {
            append_section(
                &mut instructions,
                FILE_NAME,
                "the entire project tree",
                Ok(text),
            );
        }
        let directories = scope.directories.iter().cloned().collect::<Vec<_>>();
        for relative in directories {
            let body = match scope.file(root, &root.join(&relative)) {
                Ok(None) => continue,
                Ok(Some(text)) => Ok(text.as_str()),
                Err(error) => Err(error.as_str()),
            };
            let label = relative.to_string_lossy().replace('\\', "/");
            append_section(
                &mut instructions,
                &format!("{label}/{FILE_NAME}"),
                &format!("{label} and its descendants"),
                body,
            );
        }
        Ok(instructions)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod link_tests;

#[cfg(test)]
mod dependency_tests;

#[cfg(test)]
mod snapshot_tests;

#[cfg(test)]
mod provider_tests;

/// The instructions a fresh conversation in `root` loads after naming the
/// given directories.
#[cfg(test)]
fn load(root: &Path, named: &[&str]) -> Result<String, String> {
    let mut agent = Agent::new(
        crate::backend::openrouter::OpenRouter::fixture("http://127.0.0.1:9".into()),
        crate::tools::Tools::new(root)?,
    );
    agent
        .instruction_scope
        .addresses
        .extend(named.iter().map(PathBuf::from));
    agent.refresh_project_instructions()?;
    Ok(agent.project_instructions.clone())
}
