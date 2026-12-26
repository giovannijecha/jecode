//! Restoring a session's collaborators when the observer binds to it.
use super::{Observer, Record, Tracked};
use crate::{export::Archive, json::Value, sessions::Handle};

impl Observer {
    /// Restore open assignments, never project copies. Old isolated records
    /// remain in history but cannot be resumed against the shared project.
    pub fn bind(&self, archive: Archive, handle: Option<Handle>) -> Result<(), String> {
        let mut state = self.0.state.lock().unwrap();
        let mut parent = self.0.parent.lock().unwrap();
        *parent = Some((archive.clone(), handle));
        state.records.clear();
        state.receipts.clear();
        state.last_number = 0;
        let mut latest = None;
        for event in archive.events.lock().unwrap().iter() {
            if event.get("type").and_then(Value::as_str) == Some("collaboration") {
                state.receipts.push(event.clone());
                state.last_number = state
                    .last_number
                    .max(event.get("number").and_then(Value::as_usize).unwrap_or(0));
                if let Some(records) = event.get("records").and_then(Value::as_array) {
                    for record in records {
                        state.last_number = state.last_number.max(super::sequence(record));
                    }
                }
                latest = event
                    .get("records")
                    .and_then(Value::as_array)
                    .map(<[Value]>::to_vec);
            }
        }
        let mut interrupted = Vec::new();
        if let Some(latest) = latest {
            interrupted = latest
                .iter()
                .filter(|record| {
                    matches!(
                        record.get("state").and_then(Value::as_str),
                        Some("running" | "stopping")
                    )
                })
                .filter_map(|record| record.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            state.records = latest
                .iter()
                .filter(|record| {
                    record
                        .get("closed")
                        .or_else(|| record.get("workspace_closed"))
                        != Some(&Value::Bool(true))
                        && record.get("workspace").and_then(Value::as_str) != Some("isolated")
                })
                .map(|record| Record::from_value(record).map(Tracked::new))
                .collect::<Result<_, _>>()?;
        }
        let unknown = state
            .records
            .iter()
            .filter(|record| interrupted.contains(&record.id))
            .map(|record| {
                (
                    record.id.clone(),
                    record.received_version,
                    record.title.clone(),
                )
            })
            .collect::<Vec<_>>();
        drop(state);
        drop(parent);
        for (id, version, title) in unknown {
            self.receipt(
                "unknown",
                Some(&id),
                version,
                &title,
                vec!["Previous collaborator execution has no confirmed result".into()],
            )?;
        }
        Ok(())
    }

    /// Keep existing UI and tool observers attached when committing a resume.
    /// Both sides have no running workers at this point.
    pub(crate) fn adopt_restored(&self, restored: Self, handle: Option<Handle>) {
        let mut state = self.0.state.lock().unwrap();
        let mut parent = self.0.parent.lock().unwrap();
        *state = std::mem::take(&mut *restored.0.state.lock().unwrap());
        *parent = restored
            .0
            .parent
            .lock()
            .unwrap()
            .take()
            .map(|(archive, _)| (archive, handle));
    }
}
