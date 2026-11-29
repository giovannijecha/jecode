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
    /// Directories below the working directory that the conversation named.
    named: BTreeSet<PathBuf>,
    /// Messages already searched for named directories.
    scanned: usize,
    /// This turn's reads by directory, so a file stays as read until the turn ends.
    files: BTreeMap<PathBuf, Result<Option<String>, String>>,
    /// An isolated copy reads enclosing rules from the original project.
    inherited_root: Option<PathBuf>,
}

impl Scope {
    pub(super) fn reset(&mut self) {
        self.named.clear();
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
        self.instruction_scope.files.clear();
        self.note_named_directories();
        let instructions = self.load_project_instructions()?;
        self.set_project_instructions(instructions);
        Ok(())
    }

    /// Before each request, files for directories named since the previous
    /// one join; files already read this turn stay as they were read.
    pub(super) fn extend_project_instructions(&mut self) {
        if self.note_named_directories()
            && let Ok(instructions) = self.load_project_instructions()
        {
            self.set_project_instructions(instructions);
        }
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

    /// Records the directories named by messages added since the last search:
    /// file references in user messages and paths in tool calls. Original
    /// messages survive compaction and resume, so the scope follows the
    /// conversation without separate saved state.
    fn note_named_directories(&mut self) -> bool {
        let messages = self.messages.lock().unwrap();
        let scope = &mut self.instruction_scope;
        if messages.len() < scope.scanned {
            scope.named.clear();
            scope.scanned = 0;
        }
        let before = scope.named.len();
        for message in &messages[scope.scanned..] {
            match message.get("role").and_then(Value::as_str) {
                Some("user") => {
                    let text = message.get("content").and_then(Value::as_str);
                    let tokens = text.map(crate::references::tokens).unwrap_or_default();
                    for token in tokens {
                        if token.sigil == Sigil::File {
                            scope.named.extend(self.tools.named_directory(&token.value));
                        }
                    }
                }
                Some("assistant") => {
                    let calls = message.get("tool_calls").and_then(Value::as_array);
                    for call in calls.into_iter().flatten() {
                        let name = call.get("name").and_then(Value::as_str);
                        let arguments = call.get("arguments").and_then(Value::as_str);
                        if let (Some(name), Some(arguments)) = (name, arguments) {
                            scope
                                .named
                                .extend(self.tools.addressed_directories(name, arguments));
                        }
                    }
                }
                _ => {}
            }
        }
        scope.scanned = messages.len();
        scope.named.len() != before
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
        let directories = scope
            .named
            .iter()
            .flat_map(|named| sources::chain(root, named))
            .collect::<BTreeSet<_>>();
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
        .named
        .extend(named.iter().map(PathBuf::from));
    agent.refresh_project_instructions()?;
    Ok(agent.project_instructions.clone())
}
