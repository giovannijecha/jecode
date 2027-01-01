use super::*;
use crate::attachments::Prompt;

const INLINE_RESULT_BYTES: usize = 4 * 1024;

fn receipt_record(record: &Record, persistent: bool) -> Value {
    let mut snapshot = record.value();
    // A session-backed worker publishes ToolFinished only after checkpointing
    // its full result in the child journal. A restored session ID alone does
    // not establish that the child journal owns the result.
    if persistent
        && record.child_session.is_some()
        && record.session_events.is_some()
        && let Value::Object(fields) = &mut snapshot
        && let Some(Value::Array(tools)) = fields.get_mut("tools")
    {
        // Log indices still address the same tool slots. Keep arguments,
        // summaries, change counts, outcome fields and evidence references.
        for tool in tools {
            if let Value::Object(fields) = tool {
                let name = fields
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(Value::Object(result)) = fields.get_mut("result") {
                    match name.as_deref() {
                        Some("read") => {
                            result.retain(|key, value| {
                                key != "content"
                                    || value
                                        .as_str()
                                        .is_none_or(|body| body.len() <= INLINE_RESULT_BYTES)
                            });
                        }
                        Some("execute" | "process") => {
                            for stream in ["stdout", "stderr"] {
                                if let Some(Value::Object(info)) = result.get_mut(stream) {
                                    info.retain(|key, value| {
                                        !matches!(key.as_str(), "head" | "tail")
                                            || value.as_str().is_none_or(|body| {
                                                body.len() <= INLINE_RESULT_BYTES
                                            })
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    snapshot
}

impl Observer {
    pub(crate) fn update(
        &self,
        id: &str,
        instructions: Option<String>,
        context: Option<String>,
    ) -> Result<Value, String> {
        if instructions.is_none() && context.is_none() {
            return Err("update requires instructions or context".into());
        }
        let (version, received_version) = {
            let mut state = self.0.state.lock().unwrap();
            let index = state
                .records
                .iter()
                .position(|record| record.id == id)
                .ok_or("Unknown collaborator")?;
            let worker = state
                .workers
                .iter()
                .find(|worker| worker.id == id)
                .ok_or("Collaborator worker is unavailable")?;
            let inbox = worker.inbox.clone();
            let busy = worker.busy;
            let record = &mut state.records[index];
            if matches!(record.state, "stopping" | "stopped" | "unknown") {
                return Err("Collaborator is not available".into());
            }
            // A partial update builds on the newest sent revision, even if
            // the worker has not received it yet.
            let latest = record.pending.back();
            let instructions = instructions.unwrap_or_else(|| {
                latest
                    .map_or(&record.instructions, |a| &a.instructions)
                    .clone()
            });
            let context =
                context.unwrap_or_else(|| latest.map_or(&record.context, |a| &a.context).clone());
            let old_state = record.state;
            let old_reviewed = record.reviewed;
            record.state = "running";
            record.reviewed = false;
            record.sent_version += 1;
            let version = record.sent_version;
            let received_version = record.received_version;
            record.pending.push_back(Assignment {
                version,
                instructions: instructions.clone(),
                context: context.clone(),
            });
            let title = record.title.clone();
            if let Err(error) = self.receipt_locked(
                &mut state,
                "sent",
                Some(id),
                version,
                &title,
                vec![instructions.clone()],
            ) {
                let record = &mut state.records[index];
                record
                    .pending
                    .retain(|assignment| assignment.version != version);
                record.sent_version = version - 1;
                record.state = old_state;
                record.reviewed = old_reviewed;
                return Err(error);
            }
            if busy {
                // The worker can only select an initial assignment while holding
                // this same state lock. Its handoff drains the inbox atomically.
                let queued = inbox.with(|entries| {
                    if entries
                        .push(Prompt::plain(format!(
                            "Assignment update v{version}: {instructions}\n\n{context}"
                        )))
                        .is_ok()
                    {
                        entries.record();
                        true
                    } else {
                        false
                    }
                });
                if !queued {
                    state.records[index].activity = "Update queued for follow-up".into();
                }
            } else if !state.queue.iter().any(|queued| queued == id) {
                state.queue.push_back(id.to_owned());
                state.records[index].activity = "Waiting for a free slot".into();
            }
            (version, received_version)
        };
        self.dispatch();
        Ok(Value::object([
            ("id", Value::string(id)),
            ("sent_version", Value::number(version)),
            ("received_version", Value::number(received_version)),
        ]))
    }

    pub(crate) fn receipt(
        &self,
        kind: &str,
        id: Option<&str>,
        version: usize,
        title: &str,
        details: Vec<String>,
    ) -> Result<Value, String> {
        let mut state = self.0.state.lock().unwrap();
        self.receipt_locked(&mut state, kind, id, version, title, details)
    }

    pub(super) fn receipt_locked(
        &self,
        state: &mut State,
        kind: &str,
        id: Option<&str>,
        version: usize,
        title: &str,
        details: Vec<String>,
    ) -> Result<Value, String> {
        let parent = self
            .0
            .parent
            .lock()
            .unwrap()
            .clone()
            .ok_or("Session storage is unavailable")?;
        let mut event = Value::object([
            ("type", Value::string("collaboration")),
            ("sequence", Value::number(state.receipts.len() + 1)),
            ("kind", Value::string(kind)),
            ("id", id.map_or(Value::Null, Value::string)),
            (
                "number",
                Value::number(
                    id.and_then(|id| {
                        state
                            .records
                            .iter()
                            .find(|record| record.id == id)
                            .map(|record| record.number)
                    })
                    .unwrap_or(0),
                ),
            ),
            ("title", Value::string(title)),
            ("version", Value::number(version)),
            (
                "summary",
                Value::string(format!("Agent {} {kind}", id.unwrap_or("group"))),
            ),
            (
                "details",
                Value::Array(details.iter().map(Value::string).collect()),
            ),
            (
                "records",
                Value::Array(
                    state
                        .records
                        .iter()
                        .map(|record| receipt_record(record, parent.1.is_some()))
                        .collect(),
                ),
            ),
            (
                "after_message",
                Value::number(parent.0.messages.lock().unwrap().len()),
            ),
        ]);
        self.place(state, &mut event);
        event = parent.0.redactor.value(&event);
        if let Some(handle) = &parent.1 {
            event = handle.append_event(&parent.0, event)?;
        } else {
            parent.0.events.lock().unwrap().push(event.clone());
        }
        state.receipts.push(event.clone());
        self.0.changed.notify_all();
        self.wake_receipt_observer();
        Ok(event)
    }

    #[cfg(test)]
    pub(crate) fn wait(
        &self,
        id: Option<&str>,
        timeout: Duration,
        cancellation: &crate::cancel::Cancellation,
    ) -> Result<Vec<Value>, String> {
        self.wait_with_status(id, timeout, cancellation)
            .map(|(records, _)| records)
    }

    /// Capture timeout under the lock: a report can be visible while the
    /// worker is still handing off the child, or arrive before the snapshot.
    pub(crate) fn wait_with_status(
        &self,
        id: Option<&str>,
        timeout: Duration,
        cancellation: &crate::cancel::Cancellation,
    ) -> Result<(Vec<Value>, bool), String> {
        let mut state = self.0.state.lock().unwrap();
        if id.is_some_and(|id| !state.records.iter().any(|record| record.id == id)) {
            return Err("Unknown collaborator".into());
        }
        let started = std::time::Instant::now();
        let timed_out = loop {
            if cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            // A worker settling its return still owns the child until finish_turn.
            // Wait for that handoff so an immediate Inspect close sees an idle child.
            if !state.records.iter().any(|r| {
                id.is_none_or(|id| r.id == id) && matches!(r.state, "running" | "stopping")
            }) && !state
                .workers
                .iter()
                .any(|w| w.busy && id.is_none_or(|id| w.id == id))
            {
                break false;
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break true;
            }
            state = self
                .0
                .changed
                .wait_timeout(state, remaining.min(Duration::from_millis(50)))
                .unwrap()
                .0;
        };
        drop(state);
        let records = match id {
            Some(id) => vec![self.snapshot_one(id)?],
            None => self.snapshot(),
        };
        Ok((records, timed_out))
    }

    /// Targeted calls should not clone and redact every other child's tool history.
    pub(crate) fn snapshot_one(&self, id: &str) -> Result<Value, String> {
        self.lookup(id, false)
    }

    pub(crate) fn inspect(&self, id: &str) -> Result<Value, String> {
        self.lookup(id, true)
    }

    fn lookup(&self, id: &str, include_closed: bool) -> Result<Value, String> {
        let state = self.0.state.lock().unwrap();
        let value = if let Some(record) = state.records.iter().find(|record| record.id == id) {
            record.value()
        } else if include_closed {
            state
                .closed_record(id)
                .ok_or("Unknown collaborator")?
                .clone()
        } else {
            return Err("Unknown collaborator".into());
        };
        drop(state);
        Ok(match self.redactor() {
            Some(redactor) => redactor.value(&value),
            None => value,
        })
    }

    pub(crate) fn stop(&self, id: &str) -> Result<Value, String> {
        let (receipt, idle) = {
            let mut state = self.0.state.lock().unwrap();
            let index = state
                .records
                .iter()
                .position(|record| record.id == id)
                .ok_or("Unknown collaborator")?;
            let worker = state
                .workers
                .iter()
                .find(|worker| worker.id == id)
                .ok_or("Collaborator worker is unavailable")?;
            let idle = !worker.busy;
            let cancellation = worker.cancellation.clone();
            let old_state = state.records[index].state;
            if matches!(old_state, "stopped" | "unknown") {
                return Err("Collaborator is no longer running".into());
            }
            let title = state.records[index].title.clone();
            state.records[index].state = "stopping";
            let receipt = match self.receipt_locked(
                &mut state,
                "sent",
                Some(id),
                0,
                &title,
                vec!["Stop requested".into()],
            ) {
                Ok(receipt) => receipt,
                Err(error) => {
                    state.records[index].state = old_state;
                    return Err(error);
                }
            };
            cancellation.cancel();
            if idle {
                state.queue.retain(|queued| queued != id);
            }
            (receipt, idle)
        };
        if idle {
            self.finish_stopped(id);
            self.dispatch();
        }
        Ok(receipt)
    }

    pub(crate) fn review(
        &self,
        id: &str,
        report_version: usize,
        note: String,
    ) -> Result<Value, String> {
        let mut state = self.0.state.lock().unwrap();
        let (title, previous) = {
            let record = state
                .records
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or("Unknown collaborator")?;
            if record.report.as_ref().map(|(version, _)| *version) != Some(report_version)
                || report_version != record.sent_version
                || !matches!(record.state, "returned" | "failed")
            {
                return Err("Report version is not the latest returned assignment".into());
            }
            let previous = record.reviewed;
            record.reviewed = true;
            (record.title.clone(), previous)
        };
        self.receipt_locked(
            &mut state,
            "reviewed",
            Some(id),
            report_version,
            &title,
            vec![note],
        )
        .inspect_err(|_| state.record(id).unwrap().reviewed = previous)
    }

    /// A busy worker holds its agent lock for the turn. Observe its processes
    /// independently and avoid holding collaboration state during disk reads.
    pub(crate) fn active_process_count(&self) -> usize {
        let observers = self
            .0
            .state
            .lock()
            .unwrap()
            .workers
            .iter()
            .map(|worker| worker.processes.clone())
            .collect::<Vec<_>>();
        observers
            .iter()
            .map(|observer| observer.active_count())
            .sum()
    }

    /// Dropping or cancelling a worker can stop processes started in Full.
    /// A busy worker may be starting one, so only allow idle analysis workers.
    pub(crate) fn idle_without_processes(&self, id: &str) -> bool {
        let state = self.0.state.lock().unwrap();
        let Some(worker) = state.workers.iter().find(|worker| worker.id == id) else {
            return true;
        };
        // Queued work has no busy thread yet, but can start as soon as a slot frees.
        if worker.busy || state.queue.iter().any(|queued| queued == id) {
            return false;
        }
        let processes = worker.processes.clone();
        drop(state);
        processes.active_count() == 0
    }

    pub(crate) fn close(&self, id: &str) -> Result<Value, String> {
        let idle = {
            let mut state = self.0.state.lock().unwrap();
            let index = state.workers.iter().position(|w| w.id == id);
            let record = state
                .records
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or("Unknown collaborator")?;
            if index.is_some() && record.state == "running" {
                record.state = "stopping";
            }
            let idle = index.map(|index| {
                let worker = &state.workers[index];
                worker.cancellation.cancel();
                !worker.busy
            });
            state.queue.retain(|queued| queued != id);
            idle
        };
        if idle == Some(true) {
            self.finish_stopped(id);
        }
        let worker = {
            let mut state = self.0.state.lock().unwrap();
            while state
                .workers
                .iter()
                .any(|worker| worker.id == id && worker.busy)
            {
                state = self.0.changed.wait(state).unwrap();
            }
            state
                .workers
                .iter()
                .position(|worker| worker.id == id)
                .map(|index| state.workers.remove(index))
        };
        drop(worker);
        self.dispatch();
        // Other receipts snapshot every record. Don't publish the closed flag
        // or release the display number until this receipt has been saved.
        let mut state = self.0.state.lock().unwrap();
        let record = state.record(id).ok_or("Unknown collaborator")?;
        record.closed = true;
        let title = record.title.clone();
        let version = record.received_version;
        self.receipt_locked(&mut state, "closed", Some(id), version, &title, vec![])
            .inspect_err(|_| state.record(id).unwrap().closed = false)?;
        state.records.retain(|record| record.id != id);
        Ok(Value::object([("closed", Value::Bool(true))]))
    }
}
