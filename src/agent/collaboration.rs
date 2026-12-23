use super::Agent;
use crate::{collaboration::Spec, json::Value, tools::Tools};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicU8},
    time::Duration,
};

impl Agent {
    pub(crate) fn auto_compact_preference(&self) -> Arc<AtomicU8> {
        Arc::clone(&self.auto_compact)
    }

    /// Runs an agent action and returns the model view of its result.
    pub(super) fn agent_tool(&self, arguments: &Value) -> Result<Value, String> {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        let id = arguments.get("id").and_then(Value::as_str);
        let mode = self.modes.current();
        if !mode.allows("agent", arguments) {
            return Ok(crate::mode::Mode::unavailable(
                "This collaborator operation",
            ));
        }
        let close_after = match arguments.get("close") {
            None => false,
            Some(Value::Bool(close)) if action == "review" => *close,
            _ => return Err("close must be a boolean on review".into()),
        };
        if mode == crate::mode::Mode::Inspect
            && (matches!(action, "close" | "stop") || close_after)
            && let Some(id) = id
            && !self.collaboration().idle_without_processes(id)
        {
            return Ok(crate::mode::Mode::unavailable(
                "Cancelling a busy collaborator or stopping its processes",
            ));
        }
        self.agent_action(arguments).map(|value| {
            let mut view = view::result(action, id, value);
            if action == "review" {
                // The view keeps only the reviewed record, so the visible
                // context is checked for that report alone.
                self.compact_review_receipt(&mut view);
            }
            view
        })
    }

    fn agent_action(&self, arguments: &Value) -> Result<Value, String> {
        if self.child {
            return Err("Collaborators cannot delegate or manage agents".into());
        }
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .ok_or("action must be a string")?;
        // Receipts from this call join its chapter, wherever they are shown.
        let observer = self
            .collaboration()
            .calling(arguments.get("work").and_then(Value::as_str).unwrap_or(""));
        let id = || {
            arguments
                .get("id")
                .and_then(Value::as_str)
                .ok_or("id must be a string")
        };
        match action {
            "create" => {
                let tasks = arguments
                    .get("tasks")
                    .and_then(Value::as_array)
                    .ok_or("tasks must be an array")?;
                if tasks.is_empty() {
                    return Err("tasks must contain at least one assignment".into());
                }
                let tasks = tasks
                    .iter()
                    .map(|task| {
                        let title = required(task, "title")?.to_owned();
                        let instructions = required(task, "instructions")?.to_owned();
                        let context = optional_text(task, "context")?.unwrap_or("").to_owned();
                        // Never silently run an old copy-based assignment against real files.
                        if task.get("workspace").is_some() {
                            return Err(
                                "Remove workspace: collaborators work directly in this project"
                                    .into(),
                            );
                        }
                        Ok(Spec {
                            title,
                            instructions,
                            context,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let mut created = Vec::new();
                let mut failure = None;
                for spec in tasks {
                    match observer.create(self.tools.root(), spec, |root| self.new_child(root)) {
                        Ok(value) => created.push(value),
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    }
                }
                if !created.is_empty() {
                    let titles = created
                        .iter()
                        .filter_map(|value| value.get("id").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect();
                    if let Err(error) = observer.receipt("created", None, 0, "Agents", titles) {
                        let ids = created
                            .iter()
                            .filter_map(|value| value.get("id").and_then(Value::as_str))
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        observer.abort_created(&ids);
                        return Err(error);
                    }
                }
                let ids = created
                    .iter()
                    .filter_map(|value| value.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                observer.release_created(&ids);
                if let Some(error) = failure {
                    if created.is_empty() {
                        return Err(error);
                    }
                    return Ok(Value::object([
                        ("created", Value::Array(created)),
                        ("records", Value::Array(observer.snapshot())),
                        ("error", Value::string(error)),
                    ]));
                }
                Ok(Value::object([
                    ("created", Value::Array(created)),
                    ("records", Value::Array(observer.snapshot())),
                ]))
            }
            "update" => observer.update(
                id()?,
                optional_text(arguments, "instructions")?.map(str::to_owned),
                optional_text(arguments, "context")?.map(str::to_owned),
            ),
            "list" => Ok(Value::object([(
                "records",
                Value::Array(observer.snapshot()),
            )])),
            "inspect" => {
                let id = id()?;
                observer
                    .snapshot()
                    .into_iter()
                    .find(|record| record.get("id").and_then(Value::as_str) == Some(id))
                    .ok_or("Unknown collaborator".into())
            }
            "wait" => {
                let timeout = optional_number(arguments, "timeout_ms")?.unwrap_or(60_000);
                if timeout > 60_000 {
                    return Err("timeout_ms must be at most 60000".into());
                }
                let filter = optional_text(arguments, "id")?;
                Ok(Value::object([(
                    "records",
                    Value::Array(observer.wait(
                        filter,
                        Duration::from_millis(timeout as u64),
                        &self.cancellation,
                    )?),
                )]))
            }
            "stop" => observer.stop(id()?),
            "review" => {
                let id = id()?;
                let version = arguments
                    .get("report_version")
                    .and_then(Value::as_usize)
                    .filter(|v| *v > 0)
                    .ok_or("report_version must be a positive integer")?;
                let note = required(arguments, "note")?;
                if note.trim().is_empty() {
                    return Err("review needs an assessment in note".into());
                }
                let mut receipt = observer.review(id, version, note.into())?;
                if arguments.get("close") == Some(&Value::Bool(true)) {
                    observer.close(id).map_err(|error| {
                        format!("Review recorded for {id} v{version}; close failed: {error}")
                    })?;
                    if let Value::Object(fields) = &mut receipt {
                        fields.insert("closed".into(), Value::Bool(true));
                    }
                }
                Ok(receipt)
            }
            "diff" => {
                let id = id()?;
                let path = optional_text(arguments, "path")?;
                let offset = optional_number(arguments, "offset")?.unwrap_or(0);
                let limit = optional_number(arguments, "limit")?.unwrap_or(16_384);
                if limit == 0 || limit > 65_536 {
                    return Err("limit must be 1-65536".into());
                }
                diff::recorded(&observer, id, path, offset, limit)
            }
            "close" => observer.close(id()?),
            _ => Err(format!("Unknown agent action: {action}")),
        }
    }

    fn new_child(&self, root: &Path) -> Result<Agent, String> {
        let mut backend = self.services().create(self.model().to_owned())?;
        backend.set_effort(self.effort());
        backend.set_routing(self.routing());
        backend.set_delegation(false);
        let mut child = Agent::with_backend(backend, Tools::new(root)?);
        child.child = true;
        child.modes = self.modes.clone();
        child.accounts = self.accounts.clone();
        child.auto_compact = self.auto_compact_preference();
        child.cache_retention = self.cache_retention_preference();
        child.routing_preferences = self.routing_preferences.clone();
        child.redactor.include(self.redactor.clone());
        let handle = self
            .persistence
            .as_ref()
            .ok_or("Session storage is unavailable")?;
        let home = handle.store().home().to_path_buf();
        let child_home = handle.store().collaborator_home(&handle.id());
        crate::disk::ensure_private_directory(&child_home)
            .map_err(|error| format!("Could not prepare collaborator storage: {error}"))?;
        child.parent_conversation = Some(handle.id());
        child.enable_sessions_with_attachments(&child_home, Some(&handle.store()))?;
        // References the main agent hands over resolve in its own storage.
        child.tools.inherit_references(&self.tools);

        child.skills.configure(&home);
        Ok(child)
    }
}

fn required<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} must be a string"))
}

fn optional_text<'a>(value: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    value
        .get(name)
        .map(|item| {
            item.as_str()
                .ok_or_else(|| format!("{name} must be a string"))
        })
        .transpose()
}

fn optional_number(value: &Value, name: &str) -> Result<Option<usize>, String> {
    value
        .get(name)
        .map(|item| {
            item.as_usize()
                .ok_or_else(|| format!("{name} must be an integer"))
        })
        .transpose()
}

mod diff;
mod view;

#[cfg(test)]
mod attachment_tests;
#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod lock_tests;
#[cfg(test)]
mod placement_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod shared_tests;
#[cfg(test)]
mod temporary_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod update_tests;
#[cfg(all(test, windows))]
mod windows_temp_tests;
