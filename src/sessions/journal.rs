use super::{
    Document, context,
    document::{array, integer, required},
    identifier, same_directory,
    storage::reject_special,
};
use crate::disk::private_options;
use crate::json::{self, Value};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read as _, Seek, SeekFrom, Write};
use std::path::Path;

mod state;

#[derive(Default)]
pub(super) struct Position {
    bytes: u64,
    repair: bool,
    messages: usize,
    events: usize,
    sequence: usize,
    state: Option<Value>,
    partial: String,
}

pub(super) struct Saved {
    pub document: Document,
    pub damaged: bool,
    position: Position,
}

pub(super) enum Read {
    Saved(Box<Saved>),
    NoCheckpoint,
}

pub(super) fn read(path: &Path, id: &str, directory: &Path) -> Result<Read, String> {
    read_matching(path, id, |saved| same_directory(saved, directory))
}

pub(super) fn read_matching(
    path: &Path,
    id: &str,
    matches_directory: impl Fn(&Path) -> bool,
) -> Result<Read, String> {
    reject_special(path)?;
    let mut reader = BufReader::new(
        File::open(path).map_err(|error| format!("Could not read session journal: {error}"))?,
    );
    let mut document: Option<Document> = None;
    let mut position = Position::default();
    let mut damaged = false;
    let mut checked_directory = None;
    loop {
        let mut line = Vec::new();
        let length = reader
            .read_until(b'\n', &mut line)
            .map_err(|error| error.to_string())?;
        if length == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            damaged = true;
            break;
        }
        let value =
            json::parse(std::str::from_utf8(&line).map_err(|_| "Invalid session journal UTF-8")?)?;
        if value.get("format").and_then(Value::as_str) != Some("jecode.session.journal")
            || integer(&value, "format_version")? != 4
        {
            return Err(super::UNSUPPORTED.into());
        }
        if integer(&value, "sequence")? != position.sequence as u64
            || integer(&value, "messages_from")? != position.messages as u64
            || integer(&value, "events_from")? != position.events as u64
        {
            return Err("Session journal has an invalid continuation; file left unchanged".into());
        }
        let (mut messages, mut events) = document
            .take()
            .map_or((vec![], vec![]), |doc| (doc.messages, doc.events));
        messages.extend_from_slice(array(&value, "messages")?);
        events.extend_from_slice(array(&value, "events")?);
        let mut next_state = position.state.take().unwrap_or_else(|| Value::object([]));
        let patch = required(&value, "state")?;
        if !matches!(patch, Value::Object(_)) {
            return Err("Invalid journal state patch".into());
        }
        state::apply(&mut next_state, patch);
        state::apply_partial(&mut position.partial, required(&value, "partial")?)?;
        let next = Document::parse_state(
            &state::with_partial(next_state.clone(), &position.partial)?,
            messages,
            events,
        )?;
        if next.id != id
            || checked_directory.as_ref() != Some(&next.directory)
                && !matches_directory(&next.directory)
        {
            return Err(
                "Session identifier or working directory differs; file left unchanged".into(),
            );
        }
        checked_directory = Some(next.directory.clone());
        position.bytes += length as u64;
        position.messages = next.messages.len();
        position.events = next.events.len();
        position.sequence += 1;
        position.state = Some(next_state);
        document = Some(next);
    }
    let Some(document) = document else {
        return Ok(Read::NoCheckpoint);
    };
    context::validate(&document)?;
    Ok(Read::Saved(Box::new(Saved {
        document,
        damaged,
        position,
    })))
}

impl Position {
    /// Messages and events already in the journal.
    pub(super) fn history(&self) -> (usize, usize) {
        (self.messages, self.events)
    }
}

/// One checkpoint: the document's state, whose own history is ignored, and
/// its history from the given counts on.
pub(super) struct Tail<'a> {
    pub document: &'a Document,
    pub messages_from: usize,
    pub messages: &'a [Value],
    pub events_from: usize,
    pub events: &'a [Value],
}

impl<'a> Tail<'a> {
    #[cfg(test)]
    pub fn whole(document: &'a Document) -> Self {
        Self {
            document,
            messages_from: 0,
            messages: &document.messages,
            events_from: 0,
            events: &document.events,
        }
    }
}

pub(super) fn append(
    path: &Path,
    tail: &Tail<'_>,
    position: &mut Option<Position>,
) -> Result<(), String> {
    let document = tail.document;
    reject_special(path)?;
    if path.exists()
        && fs::metadata(path)
            .map_err(|error| error.to_string())?
            .permissions()
            .readonly()
    {
        return Err("Session file is read-only".into());
    }
    if position.is_none() {
        if path.exists() {
            match read(path, &document.id, &document.directory)? {
                Read::Saved(saved) => {
                    let mut saved = *saved;
                    saved.position.repair = saved.damaged;
                    *position = Some(saved.position);
                }
                Read::NoCheckpoint => {
                    *position = Some(Position {
                        repair: fs::metadata(path).map_err(|error| error.to_string())?.len() > 0,
                        ..Position::default()
                    });
                }
            }
        } else {
            *position = Some(Position::default());
        }
    }
    let current = position.as_ref().unwrap();
    let messages = tail.messages_from + tail.messages.len();
    let events = tail.events_from + tail.events.len();
    if messages < current.messages || events < current.events {
        return Err("Session history cannot be removed from its journal".into());
    }
    if tail.messages_from > current.messages || tail.events_from > current.events {
        return Err("Session checkpoint lacks history its journal does not have".into());
    }
    let next_state = state::without_partial(document.state_value());
    let record = Value::object([
        ("format", Value::string("jecode.session.journal")),
        ("format_version", Value::number(4)),
        ("sequence", Value::number(current.sequence)),
        ("messages_from", Value::number(current.messages)),
        ("events_from", Value::number(current.events)),
        (
            "messages",
            Value::Array(tail.messages[current.messages - tail.messages_from..].to_vec()),
        ),
        (
            "events",
            Value::Array(tail.events[current.events - tail.events_from..].to_vec()),
        ),
        ("state", state::delta(current.state.as_ref(), &next_state)),
        (
            "partial",
            state::partial_delta(&current.partial, &document.pending.partial),
        ),
    ]);
    let bytes = format!("{}\n", record.encode()).into_bytes();
    if current.repair {
        repair(path, current.bytes, &bytes)?;
    } else {
        append_record(path, current.bytes, &bytes, position)?;
    }
    let current = position.as_mut().unwrap();
    current.repair = false;
    current.bytes += bytes.len() as u64;
    current.sequence += 1;
    current.messages = messages;
    current.events = events;
    current.state = Some(next_state);
    current.partial.clone_from(&document.pending.partial);
    Ok(())
}

fn append_record(
    path: &Path,
    length: u64,
    bytes: &[u8],
    position: &mut Option<Position>,
) -> Result<(), String> {
    let mut file = private_options()
        .read(true)
        .write(true)
        .create_new(length == 0 && !path.exists())
        .open(path)
        .map_err(|error| format!("Could not open session journal: {error}"))?;
    if file.metadata().map_err(|error| error.to_string())?.len() != length {
        return Err(
            "Session journal changed outside this session; saved data left unchanged".into(),
        );
    }
    file.seek(SeekFrom::End(0))
        .map_err(|error| error.to_string())?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        // A failed checkpoint must not become a later, apparently accepted turn.
        // Keep the acknowledged prefix so a staged preparation can be reverted.
        if let Err(rollback) = file.set_len(length).and_then(|_| file.sync_all()) {
            *position = None;
            return Err(format!(
                "Could not save session checkpoint: {error}; could not restore the preceding checkpoint: {rollback}. Reopen the session before continuing."
            ));
        }
        return Err(format!("Could not save session checkpoint: {error}"));
    }
    Ok(())
}

/// Never expose the last intact (possibly Full) checkpoint as a clean journal
/// without its recovery record, even if the write fails or Jecode exits.
fn repair(path: &Path, length: u64, record: &[u8]) -> Result<(), String> {
    let mut source = File::open(path).map_err(|error| error.to_string())?;
    source
        .seek(SeekFrom::Start(length))
        .map_err(|error| error.to_string())?;
    let damaged = path.with_extension(format!("jsonl.damaged-{}", identifier()));
    let mut copy = private_options()
        .write(true)
        .create_new(true)
        .open(damaged)
        .map_err(|error| error.to_string())?;
    std::io::copy(&mut source, &mut copy)
        .and_then(|_| copy.sync_all())
        .map_err(|error| format!("Could not preserve incomplete checkpoint: {error}"))?;
    crate::disk::atomic_write_with(path, |file| {
        source.rewind()?;
        if std::io::copy(&mut source.take(length), file)? != length {
            return Err(std::io::Error::other(
                "Session journal shrank during repair",
            ));
        }
        file.write_all(record)
    })
    .map_err(|error| format!("Could not repair incomplete checkpoint: {error}"))
}

#[cfg(test)]
mod replay_tests;
