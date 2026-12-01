use super::revisions::{Revisions, file_state};
use super::{Mode, Workspace, files, tree};
use crate::disk::hash;
use crate::json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

mod apply;
mod evidence;
pub(super) use evidence::inspect_file;

struct Entry {
    path: String,
    baseline: files::Fingerprint,
    last_applied: Option<files::Fingerprint>,
    child: files::Fingerprint,
    current: files::Fingerprint,
}

impl Entry {
    fn reference(&self) -> &files::Fingerprint {
        self.last_applied.as_ref().unwrap_or(&self.baseline)
    }
    fn conflict(&self) -> bool {
        &self.current != self.reference() && self.current != self.child
    }
    fn before(&self, workspace: &Workspace) -> Result<(PathBuf, &files::Fingerprint), String> {
        let base = workspace.storage.join("base");
        if self.last_applied.is_some() {
            // For a follow-up, review the proposed bytes against the current
            // project. A divergent project still produces a conflict.
            files::verify_content(&base, &self.path, &self.baseline)?;
            Ok((workspace.project.clone(), &self.current))
        } else {
            Ok((base, &self.baseline))
        }
    }
    fn status(&self) -> &'static str {
        let reference = self.reference();
        if !reference.exists() {
            "added"
        } else if !self.child.exists() {
            "deleted"
        } else if reference.label() != self.child.label() {
            "type_changed"
        } else {
            "modified"
        }
    }
    fn value(&self) -> Value {
        let mut value = Value::object([
            ("path", Value::string(&self.path)),
            ("status", Value::string(self.status())),
            ("conflict", Value::Bool(self.conflict())),
            ("baseline", self.baseline.value()),
            ("child", self.child.value()),
            ("current", self.current.value()),
        ]);
        if let (Value::Object(fields), Some(applied)) = (&mut value, &self.last_applied) {
            fields.insert("last_applied".into(), applied.value());
        }
        value
    }
}

pub(super) struct Review {
    entries: Vec<Entry>,
    token: String,
    /// Copy entries this comparison cannot represent, such as sockets.
    unsupported: tree::Omitted,
}

impl Review {
    pub(super) fn value(self, workspace: &Workspace) -> Result<Value, String> {
        let mut changed = Vec::new();
        for entry in &self.entries {
            let mut value = entry.value();
            if let Value::Object(fields) = &mut value {
                fields.insert("evidence".into(), evidence::evidence(workspace, entry)?);
            }
            changed.push(value);
        }
        let mut value = Value::object([
            ("changed", Value::Array(changed)),
            ("review_token", Value::string(self.token)),
            (
                "scope",
                Value::string(
                    "Project entries excluding .git/.jecode metadata and root target/.tmp entries",
                ),
            ),
        ]);
        if let Value::Object(fields) = &mut value {
            if let Some(omitted) = workspace.omitted() {
                fields.insert("omitted_from_copy".into(), omitted);
            }
            if self.unsupported.count > 0 {
                fields.insert("unsupported_in_copy".into(), self.unsupported.value());
            }
        }
        Ok(value)
    }
}

pub(super) fn inspect(workspace: &Workspace) -> Result<Review, String> {
    if workspace.mode == Mode::Shared {
        return Ok(Review {
            entries: Vec::new(),
            token: "shared".into(),
            unsupported: tree::Omitted::default(),
        });
    }
    workspace.owned_marker()?;
    let revisions = Revisions::load(workspace)?;
    inspect_with_references(workspace, &revisions.references(workspace)?)
}

fn inspect_with_references(
    workspace: &Workspace,
    applied: &BTreeMap<String, files::Fingerprint>,
) -> Result<Review, String> {
    let (child_names, unsupported) = tree::inventory(&workspace.root)?;
    let mut names: BTreeSet<_> = workspace.baseline.keys().cloned().collect();
    names.extend(child_names);
    // A follow-up can delete a file that was absent in the original copy.
    names.extend(applied.keys().cloned());
    let mut entries = Vec::new();
    for name in names {
        files::validate_name(&name)?;
        if unsupported.names.contains(&name) {
            continue;
        }
        let baseline = workspace
            .baseline
            .get(&name)
            .cloned()
            .unwrap_or(files::Fingerprint::Absent);
        let child = files::observe(&workspace.root, &name)?;
        let last_applied = applied.get(&name).filter(|_| file_state(&child)).cloned();
        if &child == last_applied.as_ref().unwrap_or(&baseline) {
            continue;
        }
        let current = files::observe(&workspace.project, &name)?;
        entries.push(Entry {
            path: name,
            baseline,
            last_applied,
            child,
            current,
        });
    }
    let encoded = Value::Array(entries.iter().map(Entry::value).collect()).encode();
    let digest = hash::digest(encoded.as_bytes());
    let token = format!("{:016x}{:016x}", digest.0[0], digest.0[1]);
    Ok(Review {
        entries,
        token,
        unsupported,
    })
}

pub(super) fn integrate(
    workspace: &Workspace,
    paths: &[String],
    token: &str,
) -> Result<Value, String> {
    if workspace.mode == Mode::Shared {
        return Err(
            "Shared work is already in the project; there is no separate change to integrate"
                .into(),
        );
    }
    workspace.owned_marker()?;
    let mut revisions = Revisions::load(workspace)?;
    revisions.recover(workspace)?;
    let review = inspect_with_references(workspace, &revisions.references(workspace)?)?;
    if review.token != token {
        return Err("Workspace or project changed since review; inspect again".into());
    }
    let selected: BTreeSet<_> = paths.iter().cloned().collect();
    if selected.len() != paths.len() {
        return Err("Duplicate integration path".into());
    }
    for path in &selected {
        files::validate_name(path)?;
        if !review.entries.iter().any(|entry| &entry.path == path) {
            return Err(format!("{path} is not a changed path in this review"));
        }
    }
    let mut applied = Vec::new();
    let mut already = Vec::new();
    let mut conflicts = Vec::new();
    let mut failed = Vec::new();
    let mut directory_modes = Vec::new();
    let mut selected_entries: Vec<_> = review
        .entries
        .iter()
        .filter(|entry| selected.contains(&entry.path))
        .collect();
    selected_entries.sort_by(|left, right| {
        let deletion = |entry: &Entry| {
            matches!(entry.baseline, files::Fingerprint::Directory { .. })
                && matches!(entry.child, files::Fingerprint::Absent)
        };
        match (deletion(left), deletion(right)) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (true, true) => right
                .path
                .matches('/')
                .count()
                .cmp(&left.path.matches('/').count()),
            (false, false) => left
                .path
                .matches('/')
                .count()
                .cmp(&right.path.matches('/').count()),
        }
        .then_with(|| left.path.cmp(&right.path))
    });
    for entry in selected_entries {
        // Once a path is installed, report it with the failure.
        let observed = files::verify_content(
            &workspace.storage.join("base"),
            &entry.path,
            &entry.baseline,
        )
        .and_then(|()| {
            Ok((
                files::observe(&workspace.project, &entry.path)?,
                files::observe(&workspace.root, &entry.path)?,
            ))
        });
        let (current, child) = match observed {
            Ok(observed) => observed,
            Err(error) if applied.is_empty() => return Err(error),
            Err(error) => {
                failed.push(issue(&entry.path, &error));
                break;
            }
        };
        if current != entry.current || child != entry.child {
            conflicts.push(issue(&entry.path, "changed_since_review"));
            break;
        }
        if current == child {
            already.push(Value::string(&entry.path));
            continue;
        }
        if entry.conflict() {
            conflicts.push(issue(&entry.path, "project_changed_since_baseline"));
            continue;
        }
        let state_error = match apply::install(workspace, entry, &mut revisions) {
            Ok(error) => error,
            Err(error) => {
                failed.push(issue(&entry.path, &error));
                break;
            }
        };
        applied.push(Value::string(&entry.path));
        if let Some(error) = state_error {
            failed.push(issue(&entry.path, &error));
            break;
        }
        // The path is installed: from here a failure is reported with it.
        if let files::Fingerprint::Directory { mode } = entry.child {
            match files::observe(&workspace.project, &entry.path) {
                Ok(prepared) => directory_modes.push((entry.path.clone(), prepared, mode)),
                Err(error) => {
                    failed.push(issue(&entry.path, &error));
                    break;
                }
            }
        }
    }
    for (name, prepared, mode) in directory_modes.into_iter().rev() {
        match files::observe(&workspace.project, &name) {
            Ok(current) if current == prepared => {}
            Ok(_) => {
                failed.push(issue(&name, "Directory changed before applying its mode"));
                continue;
            }
            Err(error) => {
                failed.push(issue(&name, &error));
                continue;
            }
        }
        if let Err(error) = files::apply_mode(&files::path(&workspace.project, &name)?, mode) {
            failed.push(issue(&name, &error));
        }
    }
    Ok(Value::object([
        ("applied", Value::Array(applied)),
        ("already_current", Value::Array(already)),
        ("conflicts", Value::Array(conflicts)),
        ("failed", Value::Array(failed)),
        ("review_token", Value::string(review.token)),
    ]))
}

fn issue(path: &str, reason: &str) -> Value {
    Value::object([
        ("path", Value::string(path)),
        ("reason", Value::string(reason)),
    ])
}
