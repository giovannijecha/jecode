//! One save: the checkpoint is copied out of the live document, then written
//! with the `live` lock released.

use super::{super::Document, Handle};
use crate::{json::Value, sessions::context, sessions::journal::Tail, sessions::now};
use std::{sync::Arc, time::Instant};

/// A checkpoint copied out of the live document.
struct Record {
    document: Document,
    first_request_preview: Option<String>,
    messages_from: usize,
    messages: Vec<Value>,
    events_from: usize,
    events: Vec<Value>,
}

impl Handle {
    /// A draft already in a journal must be written to its successor before
    /// the source is cleared, even if the successor has no conversation yet.
    pub(crate) fn flush_transferred_input(&self, source: &Self) -> Result<(), String> {
        let preserve_input = source.0.live.lock().unwrap().lease.is_some();
        let _io = self.0.io.lock().unwrap();
        self.save_locked_io_preserving_input(preserve_input)
    }

    pub(super) fn save_locked_io(&self) -> Result<(), String> {
        self.save_locked_io_preserving_input(false)
    }

    /// Copies under the `live` lock only the state and the history the
    /// journal lacks; the write and its sync run after the lock is released.
    /// The caller holds the `io` lock.
    fn save_locked_io_preserving_input(&self, preserve_input: bool) -> Result<(), String> {
        let (mut record, store, lease, revision, validated, masking) = {
            let mut live = self.0.live.lock().unwrap();
            if live.deleted || live.dirty.is_none() {
                return Ok(());
            }
            let keep_input = preserve_input && live.document.input.meaningful();
            if !keep_input && !live.document.meaningful() && live.lease.is_none() {
                live.dirty = None;
                return Ok(());
            }
            // A failed attempt remains dirty, with a bounded interval before retry.
            live.dirty = Some(Instant::now());
            let mut validated = live.validated.clone();
            context::validate_from(&live.document, &mut validated)?;
            // The io lock is held, so the journal cannot move meanwhile.
            let (messages, events) = live
                .lease
                .as_ref()
                .and_then(|lease| lease.history())
                .filter(|&(messages, events)| {
                    messages <= live.document.messages.len() && events <= live.document.events.len()
                })
                .unwrap_or((0, 0));
            let mut document = live.document.without_history();
            document.updated = now();
            let masking = self
                .0
                .account_mask
                .as_ref()
                .filter(|_| document.input.meaningful() || !document.input.history.is_empty())
                .map(|mask| (mask, live.redactor.clone()));
            let record = Record {
                first_request_preview: live.document.first_request_preview(),
                messages_from: messages,
                messages: live.document.messages[messages..].to_vec(),
                events_from: events,
                events: live.document.events[events..].to_vec(),
                document,
            };
            (
                record,
                live.store.clone(),
                live.lease.clone(),
                live.revision,
                validated,
                masking,
            )
        };
        // Refresh after taking the input snapshot. The live lock is free
        // throughout the scan; an error leaves the input dirty for retry.
        if let Some((mask, redactor)) = &masking {
            mask.refresh()?;
            record.document.input = record.document.input.redacted(redactor);
        }
        let document = &record.document;
        // Draft-only previews must also use the masked input before truncation.
        let preview = record
            .first_request_preview
            .unwrap_or_else(|| document.preview());
        let lease = match lease {
            Some(lease) => lease,
            None => {
                let lease = Arc::new(store.create(&document.id)?);
                self.0.live.lock().unwrap().lease = Some(lease.clone());
                lease
            }
        };
        let result = lease.save_tail(
            &Tail {
                document,
                messages_from: record.messages_from,
                messages: &record.messages,
                events_from: record.events_from,
                events: &record.events,
            },
            &preview,
            validated.prompts,
        );
        if result.is_ok() {
            let mut live = self.0.live.lock().unwrap();
            live.validated = validated;
            live.document.updated = document.updated;
            if live.revision == revision {
                if masking.is_some() {
                    live.document.input = record.document.input;
                }
                live.dirty = None;
            }
        }
        result
    }
}
