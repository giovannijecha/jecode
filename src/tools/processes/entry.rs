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
        } else if let Some(root) = &state.root {
            // A signal ends the root without a code. Do not silently consume
            // its notice while reporting only that the tree is still running.
            fields.extend(super::root::fields(root, state.outcome.is_none()));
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
        // Supervision can fail while capture is still draining. Report the
        // terminal outcome, but do not claim EOF or consume incomplete UTF-8.
        let finalized = state
            .outcome
            .as_ref()
            .is_some_and(|outcome| outcome.status != "unknown");
        let mut cursors = state.cursors;
        for (index, name) in ["stdout", "stderr"].into_iter().enumerate() {
            let stream = &self.streams[index];
            let from = state.cursors[index];
            let preview = match preview_stream(&stream.path, &stream.reference, from, finalized) {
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
    let head_budget = PREVIEW_LIMIT / 4;
    let tail_budget = PREVIEW_LIMIT - head_budget;
    let mut bytes = vec![0; available.min(PREVIEW_LIMIT as u64) as usize];
    file.seek(SeekFrom::Start(from))?;
    let (prefix, suffix) = if available > PREVIEW_LIMIT as u64 {
        let (head, tail) = bytes.split_at_mut(head_budget);
        file.read_exact(head)?;
        file.seek(SeekFrom::Start(length - tail_budget as u64))?;
        file.read_exact(tail)?;
        let skip = tail
            .iter()
            .take(3)
            .take_while(|byte| **byte & 0xC0 == 0x80)
            .count();
        (Some(&head[..complete_prefix(head)]), &tail[skip..])
    } else {
        file.read_exact(&mut bytes)?;
        (None, bytes.as_slice())
    };
    let keep = if finished {
        suffix.len()
    } else {
        complete_prefix(suffix)
    };
    let next = length - (suffix.len() - keep) as u64;
    let suffix = &suffix[..keep];
    let text = String::from_utf8_lossy(suffix);
    let mut fields = BTreeMap::from([
        ("reference".into(), Value::string(reference)),
        ("stored_bytes".into(), Value::number(length)),
        ("final".into(), Value::Bool(finished)),
        ("next".into(), Value::number(next)),
    ]);
    if prefix.is_none() && text.len() <= PREVIEW_LIMIT {
        fields.insert("head".into(), Value::string(text));
    } else {
        // Replacement characters can take more bytes than their source. Bound
        // the rendered text, but count the gap in the original saved stream.
        let prefix = prefix.unwrap_or(suffix);
        let head = String::from_utf8_lossy(prefix);
        let end = head.floor_char_boundary(head_budget);
        let start = text.ceil_char_boundary(text.len().saturating_sub(tail_budget));
        let shown = source_offset(prefix, end) + suffix.len() - source_offset(suffix, start);
        fields.insert("head".into(), Value::string(&head[..end]));
        fields.insert("tail".into(), Value::string(&text[start..]));
        fields.insert(
            "omitted_bytes".into(),
            Value::number(next - from - shown as u64),
        );
    }
    Ok(StreamPreview {
        next,
        value: Value::Object(fields),
    })
}

/// Maps a character boundary in `from_utf8_lossy` back to the saved bytes.
fn source_offset(bytes: &[u8], mut offset: usize) -> usize {
    let mut consumed = 0;
    for chunk in bytes.utf8_chunks() {
        if offset <= chunk.valid().len() {
            return consumed + offset;
        }
        offset -= chunk.valid().len() + char::REPLACEMENT_CHARACTER.len_utf8();
        consumed += chunk.valid().len() + chunk.invalid().len();
    }
    consumed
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;

    #[test]
    fn live_preview_does_not_count_deferred_utf8_as_omitted() {
        let directory = Directory::new();
        let path = directory.path().join("stdout");
        let mut bytes = vec![b'x'; PREVIEW_LIMIT + 10];
        bytes.push(0xc3);
        std::fs::write(&path, &bytes).unwrap();
        let first = preview_stream(&path, "stdout", 3, false).unwrap();
        assert_eq!(first.next, (bytes.len() - 1) as u64);
        let shown = first.value.get("head").unwrap().as_str().unwrap().len()
            + first.value.get("tail").unwrap().as_str().unwrap().len();
        let gap = first.next - 3 - shown as u64;
        assert_eq!(first.value.get("omitted_bytes"), Some(&Value::number(gap)));
        bytes.push(0xa9);
        std::fs::write(&path, &bytes).unwrap();
        let last = preview_stream(&path, "stdout", first.next, true).unwrap();
        assert_eq!(last.value.get("head"), Some(&Value::string("é")));
    }

    #[test]
    fn lossy_preview_stays_bounded_and_counts_saved_bytes() {
        let directory = Directory::new();
        let path = directory.path().join("stdout");
        for size in [PREVIEW_LIMIT / 2, PREVIEW_LIMIT * 2] {
            std::fs::write(&path, vec![0xff; size]).unwrap();
            let preview = preview_stream(&path, "stdout", 0, true).unwrap();
            let head = preview.value.get("head").unwrap().as_str().unwrap();
            let tail = preview
                .value
                .get("tail")
                .and_then(Value::as_str)
                .unwrap_or("");
            assert!(head.len() + tail.len() <= PREVIEW_LIMIT);
            let omitted = size - head.chars().count() - tail.chars().count();
            assert_eq!(
                preview.value.get("omitted_bytes"),
                Some(&Value::number(omitted))
            );
            assert_eq!(preview.next, size as u64);
        }
    }
}
