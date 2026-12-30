//! One process's waits and unified observations.

use super::{Entry, Outcome, PREVIEW_LIMIT, State, WaitEnd, complete_prefix};
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::process::RunError;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a tree may keep running after its root exits before a waiting
/// call reports that instead. Ordinary commands finish within it.
pub(super) const ROOT_SETTLE: Duration = Duration::from_millis(500);

impl Entry {
    /// Waits as a new caller. `ignore_root` keeps waiting for the whole tree;
    /// otherwise a root exit first seen during this wait ends it.
    pub(super) fn wait(
        &self,
        wait: Duration,
        cancellation: &Cancellation,
        ignore_root: bool,
    ) -> WaitEnd {
        let root_known = self.begin_wait();
        self.wait_held(wait, cancellation, ignore_root || root_known)
    }

    pub(super) fn begin_wait(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        state.waiters += 1;
        state.root.is_some()
    }

    pub(super) fn wait_held(
        &self,
        wait: Duration,
        cancellation: &Cancellation,
        root_known: bool,
    ) -> WaitEnd {
        let deadline = Instant::now().checked_add(wait);
        let mut state = self.state.lock().unwrap();
        while state.outcome.is_none() {
            if cancellation.requested() {
                return WaitEnd::Cancelled;
            }
            let mut slice = deadline.map_or(Duration::from_millis(20), |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20))
            });
            if !root_known && let Some(seen) = state.root_seen {
                let settle = ROOT_SETTLE.saturating_sub(seen.elapsed());
                if settle.is_zero() {
                    return WaitEnd::RootExited;
                }
                slice = slice.min(settle);
            }
            if slice.is_zero() {
                break;
            }
            state = self.changed.wait_timeout(state, slice).unwrap().0;
        }
        WaitEnd::Elapsed
    }

    /// Copies the latest root report into the state and wakes waiters.
    pub(super) fn observe_root(&self) -> bool {
        let root = self.watch.root();
        let mut first = false;
        self.transition(|state| {
            if state.outcome.is_none() && root.is_some() {
                first = state.root_seen.is_none();
                state.root_seen.get_or_insert_with(Instant::now);
                state.root = root;
            }
        });
        self.changed.notify_all();
        self.notify();
        first
    }

    /// A root-only notice is due only after the ordinary completion grace and
    /// only when no waiting call is about to report the same fact.
    pub(super) fn settle_root(&self) {
        let Some(scope) = self.scope.upgrade() else {
            return;
        };
        let _entries = scope.entries.lock().unwrap();
        let mut state = self.state.lock().unwrap();
        if state.outcome.is_some()
            || state
                .root_seen
                .is_none_or(|seen| seen.elapsed() < ROOT_SETTLE)
            || state.waiters > 0
            || state.root_reported
            || state.root_notice.is_some()
        {
            return;
        }
        let Some(root) = state.root.clone() else {
            return;
        };
        let sequence = scope
            .sequence
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        state.root_notice = Some((sequence, root));
        drop(state);
        drop(_entries);
        self.notify();
    }

    /// Asks a running process to stop. One that already ended keeps its outcome.
    pub(super) fn request_stop(&self) {
        let state = self.state.lock().unwrap();
        if state.outcome.is_none() {
            self.stop.cancel();
        }
    }

    pub(super) fn status_name(&self, state: &State) -> &'static str {
        match &state.outcome {
            Some(outcome) => outcome.status,
            None if self.stop.requested() => "stopping",
            None => "running",
        }
    }

    pub(super) fn root_exit_code(&self, state: &State) -> Option<i32> {
        match &state.outcome {
            Some(outcome) => outcome
                .exit_code
                .or_else(|| outcome.root.as_ref().and_then(|root| root.exit_code)),
            None => state.root.as_ref().and_then(|root| root.exit_code),
        }
    }

    pub(super) fn elapsed(&self, state: &State) -> Duration {
        state
            .finished
            .map_or_else(|| self.started.elapsed(), |end| end - self.started)
    }

    pub(super) fn status(&self, state: &State) -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("process_id".into(), Value::string(&self.id));
        fields.insert("status".into(), Value::string(self.status_name(state)));
        if let Some(code) = self.root_exit_code(state) {
            fields.insert("root_exit_code".into(), Value::number(code));
        }
        if let Some(outcome) = &state.outcome
            && let Some(error) = &outcome.error
        {
            fields.insert("error".into(), Value::string(error));
        }
        fields
    }

    /// Ends one call's wait with unified state and bounded 8 KiB stream previews.
    pub(super) fn observe(&self, end: WaitEnd) -> Result<Value, String> {
        let mut state = self.state.lock().unwrap();
        state.waiters -= 1;
        let mut fields = self.status(&state);
        let finished = state.outcome.is_some();
        let mut cursors = state.cursors;
        for (index, name) in ["stdout", "stderr"].into_iter().enumerate() {
            let stream = &self.streams[index];
            let from = state.cursors[index];
            let preview = match preview_stream(&stream.path, &stream.reference, from, finished) {
                Ok(preview) => preview,
                Err(error) => {
                    drop(state);
                    self.transition(|_| {});
                    self.settle_root();
                    return Err(format!(
                        "Could not read saved {name} for {}: {error}",
                        self.id
                    ));
                }
            };
            cursors[index] = preview.next;
            fields.insert(name.into(), preview.value);
        }
        state.cursors = cursors;
        state.reported |= finished;
        state.root_reported |= finished || state.root.is_some();
        if end == WaitEnd::Cancelled {
            fields.insert("wait_cancelled".into(), Value::Bool(true));
        }
        Ok(Value::Object(fields))
    }
}

struct StreamPreview {
    next: u64,
    value: Value,
}

/// Reads unread bytes after `from`, fitting within `PREVIEW_LIMIT` (8 KiB):
/// all new bytes when they fit, or ~25% head + ~75% tail aligned to UTF-8.
fn preview_stream(
    path: &Path,
    reference: &str,
    from: u64,
    finished: bool,
) -> std::io::Result<StreamPreview> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let from = from.min(length);
    let available = length - from;
    if available <= PREVIEW_LIMIT as u64 {
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::with_capacity(available as usize);
        (&mut file).take(available).read_to_end(&mut bytes)?;
        let keep = if finished {
            bytes.len()
        } else {
            complete_prefix(&bytes)
        };
        let next = from + keep as u64;
        let head = String::from_utf8_lossy(&bytes[..keep]).into_owned();
        let value = Value::object([
            ("reference", Value::string(reference)),
            ("stored_bytes", Value::number(length)),
            ("final", Value::Bool(finished)),
            ("next", Value::number(next)),
            ("head", Value::string(head)),
        ]);
        return Ok(StreamPreview { next, value });
    }
    let head_budget = PREVIEW_LIMIT / 4;
    let tail_budget = PREVIEW_LIMIT - head_budget;
    let mut head_bytes = vec![0u8; head_budget];
    file.seek(SeekFrom::Start(from))?;
    file.read_exact(&mut head_bytes)?;
    let head_end = complete_prefix(&head_bytes);

    let mut tail_bytes = vec![0u8; tail_budget];
    file.seek(SeekFrom::Start(length - tail_budget as u64))?;
    file.read_exact(&mut tail_bytes)?;
    let tail_start = tail_bytes
        .iter()
        .take(3)
        .take_while(|byte| **byte & 0xC0 == 0x80)
        .count();
    let tail_slice = &tail_bytes[tail_start..];
    let tail_keep = if finished {
        tail_slice.len()
    } else {
        complete_prefix(tail_slice)
    };
    let next = length - (tail_slice.len() - tail_keep) as u64;
    let omitted = available - head_end as u64 - tail_keep as u64;
    let head = String::from_utf8_lossy(&head_bytes[..head_end]).into_owned();
    let tail = String::from_utf8_lossy(&tail_slice[..tail_keep]).into_owned();
    let value = Value::object([
        ("reference", Value::string(reference)),
        ("stored_bytes", Value::number(length)),
        ("final", Value::Bool(finished)),
        ("next", Value::number(next)),
        ("head", Value::string(head)),
        ("tail", Value::string(tail)),
        ("omitted_bytes", Value::number(omitted)),
    ]);
    Ok(StreamPreview { next, value })
}

impl From<Result<crate::process::Output, RunError>> for Outcome {
    fn from(result: Result<crate::process::Output, RunError>) -> Self {
        let (status, exit_code, error) = match result {
            Ok(output) if output.cancelled => ("cancelled", None, None),
            Ok(output) if output.timed_out => ("cancelled", None, None),
            Ok(output) => ("completed", output.exit_code, None),
            Err(error) => (
                "unknown",
                None,
                Some(format!(
                    "The command started but its completion or cleanup could not be confirmed: {}. Execution may already have changed the workspace; inspect it before repeating the command.",
                    error.message
                )),
            ),
        };
        Self {
            status,
            exit_code,
            error,
            root: None,
        }
    }
}
