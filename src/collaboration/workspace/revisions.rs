use super::{Workspace, files, install};
use crate::{disk, json::Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use files::Fingerprint;

const STATE_FILE: &str = "integrations.json";
const APPLIED: &str = "applied_files";
const PENDING: &str = "pending_integration";

pub(super) fn file_state(state: &Fingerprint) -> bool {
    matches!(state, Fingerprint::File { .. } | Fingerprint::Absent)
}

fn file_reference(value: &Value) -> Result<Fingerprint, String> {
    let fingerprint = Fingerprint::from_value(value)
        .map_err(|error| format!("Invalid applied file reference: {error}"))?;
    if !file_state(&fingerprint)
        || fingerprint.value() != *value
        || matches!(&fingerprint, Fingerprint::File { digest, .. }
            if digest.len() != 32 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err("Invalid applied file reference".into());
    }
    Ok(fingerprint)
}

/// An intent is saved before changing a project file. A replacement consumes
/// its staging file. A deletion moves the original into a private sibling
/// directory, so recovery can tell whether either rename took place.
pub(super) struct Pending {
    path: String,
    staging: String,
    before: Fingerprint,
    after: Fingerprint,
    outcome: Option<bool>,
}

impl Pending {
    pub(super) fn new(
        path: &str,
        staging: &Path,
        before: &Fingerprint,
        after: &Fingerprint,
    ) -> Self {
        Self {
            path: path.into(),
            staging: staging
                .file_name()
                .and_then(|name| name.to_str())
                .expect("generated staging name is UTF-8")
                .into(),
            before: before.clone(),
            after: after.clone(),
            outcome: None,
        }
    }

    fn from_value(value: &Value) -> Result<Self, String> {
        let field = |key| value.get(key).ok_or("Incomplete integration intent");
        let path = field("path")?.as_str().ok_or("Invalid integration path")?;
        files::validate_name(path)?;
        let staging = field("staging")?
            .as_str()
            .filter(|name| disk::temporary_name(name))
            .ok_or("Invalid integration staging name")?;
        let before = file_reference(field("before")?)?;
        let after = file_reference(field("after")?)?;
        if before == after {
            return Err("Integration intent has no file change".into());
        }
        let outcome = match value.get("installed") {
            Some(Value::Bool(installed)) => Some(*installed),
            None => None,
            _ => return Err("Invalid integration outcome".into()),
        };
        Ok(Self {
            path: path.into(),
            staging: staging.into(),
            before,
            after,
            outcome,
        })
    }

    fn value(&self) -> Value {
        let mut fields = BTreeMap::from([
            ("path".into(), Value::string(&self.path)),
            ("staging".into(), Value::string(&self.staging)),
            ("before".into(), self.before.value()),
            ("after".into(), self.after.value()),
        ]);
        if let Some(installed) = self.outcome {
            fields.insert("installed".into(), Value::Bool(installed));
        }
        Value::Object(fields)
    }

    fn staged_name(&self) -> String {
        match self.path.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{}", self.staging),
            None => self.staging.clone(),
        }
    }

    fn artifact(&self) -> (String, &Fingerprint) {
        let staging = self.staged_name();
        if self.after.exists() {
            (staging, &self.after)
        } else {
            (format!("{staging}/original"), &self.before)
        }
    }

    fn artifact_present(&self, workspace: &Workspace) -> Result<bool, String> {
        let (name, expected) = self.artifact();
        match files::observe(&workspace.project, &name)? {
            Fingerprint::Absent => Ok(false),
            observed if &observed == expected => Ok(true),
            _ => Err(format!("Integration staging changed for {}", self.path)),
        }
    }

    fn installed(&self, workspace: &Workspace) -> Result<bool, String> {
        if let Some(installed) = self.outcome {
            return Ok(installed);
        }
        // Absence means a replacement was installed. Presence means a
        // deletion was installed. A failed operation retains its evidence.
        Ok(self.artifact_present(workspace)? != self.after.exists())
    }

    fn cleanup(&self, workspace: &Workspace) -> Result<(), String> {
        if self.artifact_present(workspace)? {
            let (name, _) = self.artifact();
            install::remove(&files::path(&workspace.project, &name)?)
                .map_err(|error| error.to_string())?;
        }
        if !self.after.exists() {
            let directory = files::path(&workspace.project, &self.staged_name())?;
            match fs::remove_dir(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }
}

pub(super) struct Revisions {
    applied: BTreeMap<String, Fingerprint>,
    pending: Option<Pending>,
}

impl Revisions {
    pub(super) fn load(workspace: &Workspace) -> Result<Self, String> {
        let marker = Self::read_state(workspace)?.unwrap_or(Value::Null);
        Self::decode(&marker)
    }

    fn read_state(workspace: &Workspace) -> Result<Option<Value>, String> {
        let path = workspace.storage.join(STATE_FILE);
        let Some(metadata) = disk::metadata_if_present(&path).map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        if !metadata.is_file() || disk::linked(&metadata) {
            return Err("Workspace integration state is not a regular file".into());
        }
        let text = fs::read_to_string(path)
            .map_err(|error| format!("Could not read integration state: {error}"))?;
        let marker = crate::json::parse(&text)
            .map_err(|error| format!("Invalid integration state: {error}"))?;
        if marker.get("owner") != Some(&workspace.value()) {
            return Err("Integration state belongs to another workspace".into());
        }
        Ok(Some(marker))
    }

    fn decode(marker: &Value) -> Result<Self, String> {
        let mut applied = BTreeMap::new();
        if let Some(value) = marker.get(APPLIED) {
            let Value::Object(files) = value else {
                return Err("Invalid applied file references".into());
            };
            for (path, fingerprint) in files {
                files::validate_name(path)?;
                applied.insert(path.clone(), file_reference(fingerprint)?);
            }
        }
        let pending = marker.get(PENDING).map(Pending::from_value).transpose()?;
        if let Some(pending) = &pending
            && pending.outcome == Some(true)
            && applied.get(&pending.path) != Some(&pending.after)
        {
            return Err("Applied file reference differs from the settled integration".into());
        }
        Ok(Self { applied, pending })
    }

    fn save(&self, workspace: &Workspace) -> Result<(), String> {
        let mut marker = BTreeMap::from([("owner".into(), workspace.value())]);
        marker.insert(
            APPLIED.into(),
            Value::Object(
                self.applied
                    .iter()
                    .map(|(path, state)| (path.clone(), state.value()))
                    .collect(),
            ),
        );
        if let Some(pending) = &self.pending {
            marker.insert(PENDING.into(), pending.value());
        }
        disk::atomic_write(
            &workspace.storage.join(STATE_FILE),
            Value::Object(marker).encode().as_bytes(),
        )
        .map_err(|error| format!("Could not save integration state: {error}"))
    }

    pub(super) fn references(
        &self,
        workspace: &Workspace,
    ) -> Result<BTreeMap<String, Fingerprint>, String> {
        let mut applied = self.applied.clone();
        if let Some(pending) = &self.pending
            && pending.installed(workspace)?
        {
            applied.insert(pending.path.clone(), pending.after.clone());
        }
        Ok(applied)
    }

    pub(super) fn begin(&mut self, workspace: &Workspace, pending: Pending) -> Result<(), String> {
        self.pending = Some(pending);
        if let Err(error) = self.save(workspace) {
            let pending = self.pending.as_ref().expect("intent was prepared");
            // Directory syncing can fail after the marker is replaced. Keep
            // the staging file whenever the saved intent might refer to it.
            if Self::read_state(workspace).is_ok_and(|state| {
                state.as_ref().and_then(|marker| marker.get(PENDING)) != Some(&pending.value())
            }) && let Err(cleanup) = pending.cleanup(workspace)
            {
                return Err(format!("{error}. Could not discard staging: {cleanup}"));
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, workspace: &Workspace, installed: bool) -> Result<(), String> {
        let pending = self
            .pending
            .as_mut()
            .expect("integration has a saved intent");
        if installed {
            self.applied
                .insert(pending.path.clone(), pending.after.clone());
            if pending.after.exists() {
                // The replacement consumed its staging file.
                self.pending = None;
                return self.save(workspace);
            }
        }
        // Record the outcome before removing a retained source or stage.
        pending.outcome = Some(installed);
        self.save(workspace)?;
        self.clean_settled(workspace)
    }

    fn clean_settled(&mut self, workspace: &Workspace) -> Result<(), String> {
        self.pending
            .take()
            .expect("settled intent")
            .cleanup(workspace)?;
        self.save(workspace)
    }

    pub(super) fn recover(&mut self, workspace: &Workspace) -> Result<(), String> {
        if let Some(pending) = &self.pending {
            if pending.outcome.is_some() {
                self.clean_settled(workspace)?;
            } else {
                let installed = pending.installed(workspace)?;
                self.finish(workspace, installed)?;
            }
        }
        Ok(())
    }

    pub(super) fn clean_for_close(workspace: &Workspace) -> Result<(), String> {
        let Some(marker) = Self::read_state(workspace)? else {
            return Ok(());
        };
        let Some(value) = marker.get(PENDING) else {
            return Ok(());
        };
        let pending = Pending::from_value(value)?;
        if pending.outcome.is_some() {
            pending.cleanup(workspace)
        } else {
            // Settling first keeps an uninstalled replacement distinguishable
            // if closing the workspace is interrupted after staging cleanup.
            Self::decode(&marker)?.recover(workspace)
        }
    }

    pub(super) fn remove_state(workspace: &Workspace) -> Result<(), String> {
        if Self::read_state(workspace)?.is_some() {
            fs::remove_file(workspace.storage.join(STATE_FILE))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
