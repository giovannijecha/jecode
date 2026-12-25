//! Local inspection and stop control for one conversation's processes.
//!
//! Reads take caller-supplied byte windows over the saved, credential-masked
//! streams, so they never advance the cursors behind the model's results.
//! The handle is weak: it neither extends processes nor survives the
//! conversation that owned them.

use super::{Completion, Entry, Registry, RootNotice, Scope, complete_prefix, legacy};
use crate::redact::Redactor;
use crate::tools::OUTPUT_LIMIT;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const ENDED: &str = "The conversation that owned these processes has ended";
const STREAMS: [&str; 2] = ["stdout", "stderr"];

#[derive(Clone)]
pub struct Observer {
    scope: Weak<Scope>,
    session: Option<PathBuf>,
    redactor: Redactor,
}

/// A local transcript update, ordered across root and final outcomes together.
#[derive(Clone, Debug)]
pub enum Notice {
    Root(RootNotice),
    Finished(Completion),
}

impl Notice {
    pub(crate) fn sequence(&self) -> usize {
        match self {
            Self::Root(root) => root.sequence,
            Self::Finished(done) => done.sequence,
        }
    }
}

impl Registry {
    /// A local handle that never extends the conversation's processes.
    pub(in crate::tools) fn observer(
        &self,
        redactor: Redactor,
        session: Option<&Path>,
    ) -> Observer {
        Observer {
            scope: Arc::downgrade(&self.scope.lock().unwrap()),
            session: session.map(Path::to_owned),
            redactor,
        }
    }

    /// One ordered view of news still owed to the model. Holding the list
    /// lock keeps a newer final outcome from passing an earlier root exit.
    pub(in crate::tools) fn pending_notices(&self, redactor: &Redactor) -> Vec<Notice> {
        let scope = self.scope();
        let entries = scope.entries.lock().unwrap();
        let mut notices = Vec::new();
        for entry in entries.iter() {
            let state = entry.state.lock().unwrap();
            if !state.root_reported
                && let Some((sequence, root)) = &state.root_notice
            {
                notices.push(Notice::Root(entry.root_notice(*sequence, root, redactor)));
            }
            if !state.reported && state.sequence.is_some() {
                notices.push(Notice::Finished(entry.completion(&state, redactor)));
            }
        }
        notices.sort_by_key(Notice::sequence);
        notices
    }
}

/// One process as the registry reports it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub id: String,
    pub command: String,
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    /// The root's exit while this supervised process may still be running.
    pub root: Option<crate::process::RootExit>,
    pub started: Instant,
    pub finished: Option<Instant>,
    /// A tool call is waiting for it, and can be released into the background.
    pub awaited: bool,
    /// None for ordinary processes, otherwise true unless the user muted alerts.
    pub alerts: Option<bool>,
}

impl Process {
    pub fn active(&self) -> bool {
        matches!(self.status, "running" | "stopping")
    }

    /// A surviving application from an older build, not a runtime process.
    pub fn legacy(&self) -> bool {
        legacy::is_record(&self.id)
    }

    /// How long it ran, or has been running.
    pub fn elapsed(&self) -> Duration {
        self.finished
            .map_or_else(|| self.started.elapsed(), |end| end - self.started)
    }

    /// The status, with the exit code when one is known.
    pub fn label(&self) -> String {
        if self.active()
            && let Some(root) = &self.root
        {
            return format!("{} · {}", self.status, Self::root_detail(root));
        }
        match (self.status, self.exit_code) {
            ("exited", Some(code)) => format!("exited {code}"),
            ("timed_out", _) => "timed out".into(),
            ("unknown", _) => "outcome unknown".into(),
            (status, _) => status.into(),
        }
    }

    /// Both local interfaces show the root separately from the live tree state.
    pub(crate) fn root_detail(root: &crate::process::RootExit) -> String {
        let code = root
            .exit_code
            .map_or_else(|| "without code".into(), |code| code.to_string());
        let waiting = match &root.remaining {
            None => "output still open".into(),
            Some(remaining) if remaining.count == 1 => "1 descendant running".into(),
            Some(remaining) => format!("{} descendants running", remaining.count),
        };
        format!("root exited {code} · {waiting}")
    }
}

/// A bounded byte range of a saved stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// The newest bytes.
    Tail,
    /// Bytes that end at this offset.
    Before(u64),
    /// Bytes that start at this offset.
    After(u64),
}

/// Visible text from saved bytes in `start..end` of a stream of `length` bytes.
/// Masking may change the text length without changing saved-byte offsets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub text: String,
    pub start: u64,
    pub end: u64,
    pub length: u64,
}

/// The local UI drains monitor batches, independently of the model's notices.
#[derive(Default)]
pub struct Observation {
    pub cursor: usize,
    pub notices: Vec<Notice>,
    pub updates: Vec<crate::json::Value>,
    pub deadline: Option<Instant>,
}

impl Observer {
    /// Take updates and lifecycle notices under the same lock so an exit can
    /// never overtake the last batch from its process.
    pub fn notices_since(&self, cursor: usize) -> Observation {
        let mut seen = Observation {
            cursor,
            ..Observation::default()
        };
        let Some(scope) = self.scope.upgrade() else {
            return seen;
        };
        let entries = scope.entries.lock().unwrap();
        let notices = &mut seen.notices;
        for entry in entries.iter() {
            let state = entry.state.lock().unwrap();
            if let Some(update) = entry.take_update(&state, &mut seen.deadline, &self.redactor) {
                seen.updates.push(update);
            }
            if let Some((sequence, root)) = &state.root_notice
                && *sequence > cursor
            {
                notices.push(Notice::Root(entry.root_notice(
                    *sequence,
                    root,
                    &self.redactor,
                )));
            }
            if state.sequence.is_some_and(|sequence| sequence > cursor) {
                notices.push(Notice::Finished(entry.completion(&state, &self.redactor)));
            }
        }
        notices.sort_by_key(Notice::sequence);
        seen.cursor = notices.last().map_or(cursor, Notice::sequence);
        seen
    }

    fn terminal(&self, id: &str) -> Result<std::sync::Arc<crate::pty::Control>, String> {
        let scope = self.scope.upgrade().ok_or(ENDED)?;
        let entries = scope.entries.lock().unwrap();
        let entry = entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| format!("No process {id} belongs to this conversation runtime"))?;
        if entry.stop.requested() || entry.state.lock().unwrap().outcome.is_some() {
            return Err("The process has ended or is stopping".into());
        }
        entry
            .terminal
            .clone()
            .ok_or_else(|| "This process has no interactive terminal".into())
    }

    pub fn terminal_size(&self, id: &str) -> Option<(u16, u16)> {
        let scope = self.scope.upgrade()?;
        let entries = scope.entries.lock().unwrap();
        entries
            .iter()
            .find(|entry| entry.id == id)?
            .terminal
            .as_ref()
            .map(|terminal| terminal.size())
    }

    /// Writes local user input without creating a model message or tool call.
    pub fn write_direct(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        self.terminal(id)?.write_direct(bytes)
    }

    pub fn interrupt_direct(&self, id: &str) -> Result<(), String> {
        self.terminal(id)?.interrupt_direct()
    }

    pub fn resize_direct(&self, id: &str, size: (u16, u16)) -> Result<(), String> {
        self.terminal(id)?.resize_direct(size)
    }

    /// Whether both handles observe the same conversation runtime.
    pub fn same(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.scope, &other.scope) && self.session == other.session
    }

    /// Active processes in launch order, then finished ones, the latest
    /// first; `None` once the owning conversation has ended.
    pub fn processes(&self) -> Option<Vec<Process>> {
        let scope = self.scope.upgrade()?;
        let entries = scope.entries.lock().unwrap();
        let mut processes: Vec<_> = entries.iter().map(|entry| self.process(entry)).collect();
        drop(entries);
        if let Some(session) = self.session.as_deref() {
            processes.extend(legacy::running(session, &self.redactor));
        }
        processes.sort_by_key(|process| (!process.active(), std::cmp::Reverse(process.finished)));
        Some(processes)
    }

    pub(crate) fn active_count(&self) -> usize {
        self.processes().map_or(0, |processes| {
            processes.iter().filter(|p| p.active()).count()
        })
    }

    /// Processes still running after their launching call returned.
    pub fn background_count(&self) -> usize {
        let Some(scope) = self.scope.upgrade() else {
            return 0;
        };
        let entries = scope.entries.lock().unwrap();
        entries
            .iter()
            .filter(|entry| {
                let state = entry.state.lock().unwrap();
                state.outcome.is_none() && state.returned
            })
            .count()
    }

    /// Terminal transitions no call reported, after this reader's own
    /// `cursor`; independent of what the model has received.
    #[cfg(test)]
    pub fn completions_since(&self, cursor: usize) -> (usize, Vec<Completion>) {
        let Some(scope) = self.scope.upgrade() else {
            return (cursor, Vec::new());
        };
        let completions = scope.completions_after(cursor, &self.redactor, |_| true);
        let next = completions.last().map_or(cursor, |last| last.sequence);
        (next, completions)
    }

    /// Root exits retained independently of the terminal completion cursor.
    #[cfg(test)]
    pub fn root_notices_since(&self, cursor: usize) -> (usize, Vec<super::RootNotice>) {
        let Some(scope) = self.scope.upgrade() else {
            return (cursor, Vec::new());
        };
        let notices = scope.root_notices_after(cursor, &self.redactor, |_| true);
        let next = notices.last().map_or(cursor, |last| last.sequence);
        (next, notices)
    }

    /// Wake the local UI on process changes or a new monitor batch.
    pub fn on_change(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        if let Some(scope) = self.scope.upgrade() {
            scope.set_listener(listener);
        }
    }

    /// The local UI can mute or resume an existing filter, never edit it.
    #[cfg(test)]
    pub fn toggle_alerts(&self, id: &str) -> Result<bool, String> {
        let scope = self.scope.upgrade().ok_or(ENDED)?;
        let entry = scope
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or("Process is no longer available")?;
        entry.change_alerts(|updates| updates.toggle())
    }

    /// Returns control from any call waiting for this process, leaving the
    /// process running; nothing restarts and no output is consumed.
    #[cfg(test)]
    pub fn move_to_background(&self, id: &str) -> Result<Process, String> {
        let scope = self.scope.upgrade().ok_or(ENDED)?;
        let entry = scope
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or_else(|| {
                self.redactor.text(&format!(
                    "No process {id} belongs to this conversation runtime"
                ))
            })?;
        {
            let mut state = entry.state.lock().unwrap();
            if state.outcome.is_some() || state.waiters == 0 {
                return Err("No call is waiting for this process".into());
            }
            state.released = state.released.wrapping_add(1);
        }
        entry.changed.notify_all();
        Ok(self.process(&entry))
    }

    /// Requests a stop without waiting for supervision or reading model output.
    /// A finished process returns its final state unchanged.
    pub fn request_stop(&self, id: &str) -> Result<Process, String> {
        self.request_stop_matching(id, None)
    }

    pub(crate) fn request_stop_matching(
        &self,
        id: &str,
        confirmed: Option<&str>,
    ) -> Result<Process, String> {
        let scope = self.scope.upgrade().ok_or(ENDED)?;
        if legacy::is_record(id) {
            let path = self.session.as_ref().ok_or(ENDED)?.join(id);
            let mut app = legacy::live(&path)?.ok_or("Legacy application is no longer running")?;
            if confirmed.is_some_and(|command| command != app.process(&self.redactor).command) {
                return Err("Legacy application changed before stop".into());
            }
            app.stop()?;
            return Ok(app.process(&self.redactor));
        }
        let entry = scope
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or_else(|| {
                self.redactor.text(&format!(
                    "No process {id} belongs to this conversation runtime"
                ))
            })?;
        entry.request_stop();
        Ok(self.process(&entry))
    }

    /// Reads `window` of stream 0 (stdout) or 1 (stderr).
    pub fn read(&self, id: &str, stream: usize, window: Window) -> Result<Page, String> {
        if legacy::is_record(id) {
            return Ok(Page {
                text: "Legacy applications have no saved output.".into(),
                ..Page::default()
            });
        }
        let name = STREAMS.get(stream).ok_or("Unknown process stream")?;
        let scope = self.scope.upgrade().ok_or(ENDED)?;
        // Holding the list lets cleanup wait for this bounded read; once
        // cleanup has taken the list, no further read can begin.
        let entries = scope.entries.lock().unwrap();
        let entry = entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| format!("No process {id} belongs to this conversation runtime"))?;
        // A final state read first guarantees that the saved stream is complete.
        let finished = entry.state.lock().unwrap().outcome.is_some();
        read_window(
            &entry.streams[stream].path,
            window,
            finished,
            &self.redactor,
        )
        .map_err(|error| {
            self.redactor
                .text(&format!("Could not read saved {name} for {id}: {error}"))
        })
    }

    fn process(&self, entry: &Entry) -> Process {
        let state = entry.state.lock().unwrap();
        let outcome = state.outcome.as_ref();
        Process {
            id: entry.id.clone(),
            command: self.redactor.text(&entry.command),
            status: entry.status_name(&state),
            exit_code: outcome.and_then(|outcome| outcome.exit_code),
            error: outcome
                .and_then(|outcome| outcome.error.as_deref())
                .map(|error| self.redactor.text(error)),
            root: state
                .root
                .as_ref()
                .or_else(|| outcome.and_then(|outcome| outcome.root.as_ref()))
                .map(|root| super::root::redacted(root, &self.redactor)),
            started: entry.started,
            finished: state.finished,
            alerts: state.alerts(),
            awaited: state.outcome.is_none() && state.waiters > 0,
        }
    }
}

/// Reads at most `OUTPUT_LIMIT` saved bytes; see `read_bounded`.
pub(super) fn read_window(
    path: &Path,
    window: Window,
    finished: bool,
    redactor: &Redactor,
) -> std::io::Result<Page> {
    read_bounded(path, window, finished, redactor, OUTPUT_LIMIT)
}

/// Reads at most `limit` saved bytes. The redactor may read bounded
/// context around the window; its replacement text does not change offsets.
/// A window cut by the limit starts and ends on UTF-8 boundaries; while the
/// process runs, a trailing incomplete sequence waits for a later read.
pub(super) fn read_bounded(
    path: &Path,
    window: Window,
    finished: bool,
    redactor: &Redactor,
    limit: usize,
) -> std::io::Result<Page> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let limit = limit as u64;
    let (mut start, end) = match window {
        Window::Tail => (length.saturating_sub(limit), length),
        Window::Before(end) => {
            let end = end.min(length);
            (end.saturating_sub(limit), end)
        }
        Window::After(start) => {
            let start = start.min(length);
            (start, start.saturating_add(limit).min(length))
        }
    };
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    (&mut file).take(end - start).read_to_end(&mut bytes)?;
    if start > 0 && !matches!(window, Window::After(_)) {
        let skip = bytes
            .iter()
            .take(3)
            .take_while(|byte| **byte & 0xC0 == 0x80)
            .count();
        bytes.drain(..skip);
        start += skip as u64;
    }
    if !finished || end < length {
        bytes.truncate(complete_prefix(&bytes));
    }
    let mut end = start + bytes.len() as u64;
    let text = if let Some(overlap) = redactor.boundary_overlap() {
        let overlap = overlap as u64;
        let context_start = start.saturating_sub(overlap);
        let context_end = end.saturating_add(overlap).min(length);
        file.seek(SeekFrom::Start(context_start))?;
        let mut context = Vec::new();
        (&mut file)
            .take(context_end - context_start)
            .read_to_end(&mut context)?;
        if !finished {
            let (safe, _) = redactor.byte_prefix(&context, false);
            end = end.min((context_start + safe as u64).max(start));
        }
        redactor.byte_window(
            &context,
            (start - context_start) as usize,
            (end - context_start) as usize,
        )
    } else {
        bytes
    };
    Ok(Page {
        text: String::from_utf8_lossy(&text).into_owned(),
        start,
        end,
        length,
    })
}
