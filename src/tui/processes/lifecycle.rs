//! What the interface does as processes start and end: the wake, the footer's
//! count, the completion row and the idle continuation.

use crate::json::Value;
use crate::tui::{App, PendingAlert, Worker, activity, state::Item};
use std::time::{Duration, Instant};

// The journal is append-only. Save the first row immediately and checkpoint
// a busy row at most twice a minute, plus a final snapshot when it closes.
const ALERT_INTERVAL: Duration = Duration::from_secs(30);

impl App {
    /// Register the local consumer. The first marked line wakes even an idle UI.
    pub(in crate::tui) fn watch_processes(&self) {
        let waker = self.terminal.as_ref().map(|terminal| terminal.waker());
        self.process_observer
            .on_change(std::sync::Arc::new(move || {
                if let Some(waker) = &waker {
                    waker.wake();
                }
            }));
    }

    /// Shows completions and the footer's count. Reads the observer's own
    /// position, so it never takes anything from the model's delivery.
    pub(in crate::tui) fn poll_processes(&mut self) -> bool {
        self.sync_process_observer();
        let seen = self.process_observer.notices_since(self.process_cursor);
        self.process_cursor = seen.cursor;
        self.process_update_due = seen.deadline;
        let mut dirty = !seen.updates.is_empty() || !seen.notices.is_empty();
        let outcomes = seen.notices.into_iter().map(|notice| {
            use crate::tools::processes::Notice;
            let (kind, mut value) = match notice {
                Notice::Root(root) => ("process_root_exited", root.value()),
                Notice::Finished(done) => ("process_finished", done.value()),
            };
            if let Value::Object(fields) = &mut value {
                fields.insert("type".into(), Value::string(kind));
            }
            value
        });
        for event in seen.updates.into_iter().chain(outcomes) {
            self.record_process_event(event);
        }
        dirty |= self.checkpoint_alerts();
        let background = self.process_observer.background_count();
        if self.state.background_processes != background {
            self.state.background_processes = background;
            dirty = true;
        }
        dirty
    }

    pub(super) fn record_process_event(&mut self, event: Value) {
        let in_turn = self.state.tool_details.active;
        let revision = self.state.extend_alert(&event);
        let first = revision.is_none();
        if first
            && self
                .pending_alerts
                .front()
                .is_some_and(|alert| !alert.retrying)
            && let Err(error) = self.flush_alerts()
        {
            self.warn(&error);
        }
        let (at, event) =
            revision.unwrap_or_else(|| (self.state.process_receipt(event.clone()), event));
        if event.get("update_id").is_none() {
            if let Err(error) = self.save_process_event(event, at, in_turn) {
                self.warn(&format!("Process result could not be saved: {error}"));
            }
            return;
        }
        // Coalesce only revisions of the same receipt. A different group must
        // never displace a failed first snapshot or checkpoint awaiting retry.
        if let Some(last) = self.pending_alerts.back_mut()
            && last.event.get("update_id") == event.get("update_id")
        {
            last.at = at;
            last.event = event;
            return;
        }
        self.pending_alerts.push_back(PendingAlert {
            due: Instant::now() + ALERT_INTERVAL,
            retrying: false,
            at,
            event,
            in_turn,
        });
        if first
            && self.pending_alerts.len() == 1
            && let Err(error) = self.flush_alerts()
        {
            self.warn(&error);
        }
    }

    fn checkpoint_alerts(&mut self) -> bool {
        let mut dirty = false;
        if let Some(alert) = self.pending_alerts.front() {
            let end = self.state.items.len()
                - usize::from(matches!(
                    self.state.items.last(),
                    Some(Item::Streaming { .. })
                ));
            if (Instant::now() >= alert.due || (!alert.retrying && end != alert.at + 1))
                && let Err(error) = self.flush_alerts()
            {
                self.warn(&error);
                dirty = true;
            }
        }
        if let Some(alert) = self.pending_alerts.front() {
            self.process_update_due = Some(
                self.process_update_due
                    .map_or(alert.due, |due| due.min(alert.due)),
            );
        }
        dirty
    }

    pub(in crate::tui) fn flush_alerts(&mut self) -> Result<(), String> {
        while let Some(alert) = self.pending_alerts.front() {
            if let Err(error) = self.save_process_event(
                alert.event.clone(),
                alert.at.min(self.state.items.len()),
                alert.in_turn,
            ) {
                // A failed journal must not turn every UI poll into another write.
                // Explicit saves (switch, quit) can still retry immediately.
                let alert = self.pending_alerts.front_mut().unwrap();
                alert.due = Instant::now() + ALERT_INTERVAL;
                alert.retrying = true;
                return Err(format!("Process update could not be saved: {error}"));
            }
            self.pending_alerts.pop_front();
        }
        Ok(())
    }

    /// Save the visible row independently of delivery to the model. The
    /// process registry keeps its separate `reported` flag until acceptance.
    fn save_process_event(&self, mut event: Value, at: usize, in_turn: bool) -> Result<(), String> {
        let Value::Object(fields) = &mut event else {
            unreachable!("a process event is an object")
        };
        fields.insert("in_turn".into(), Value::Bool(in_turn));
        // A receipt can be in the live conversation before the worker's
        // checkpoint. The durable event must retain the row it followed.
        if let Some(id) = self.state.items[..at]
            .iter()
            .rev()
            .find_map(|item| match item {
                Item::Tool { id, .. }
                    if !id.starts_with("process:")
                        && !id.starts_with("process-root:")
                        && !id.starts_with("process-update:") =>
                {
                    Some(id)
                }
                _ => None,
            })
        {
            fields.insert("after_tool".into(), Value::string(id));
        }
        fields.insert(
            "after_message".into(),
            Value::number(self.archive.messages.lock().unwrap().len()),
        );
        if let Some(handle) = &self.persistence {
            handle.append_event(&self.archive, event)?;
        } else {
            let mut events = self.archive.events.lock().unwrap();
            // Only lifecycle events can also be saved by the worker.
            if event.get("update_id").is_some()
                || !events.iter().any(|saved| {
                    saved.get("type") == event.get("type")
                        && saved.get("process_id") == event.get("process_id")
                })
            {
                events.push(event);
            }
        }
        Ok(())
    }

    /// Continues an idle conversation when a process ended by itself. The
    /// user's explicit stop, a failed turn, or anything waiting for the user
    /// holds it back; the next request carries the completion either way.
    pub(in crate::tui) fn start_process_continuation(&mut self) -> bool {
        if !self.process_auto_resume
            || !self.idle()
            || !self.state.queue.is_empty()
            || self.state.selector.is_some()
            || self.state.quitting.is_some()
            || self.state.question.is_some()
            || self
                .agent
                .as_ref()
                .is_none_or(|agent| !agent.can_continue_processes())
        {
            return false;
        }
        let agent = self.hold();
        self.state.begin_process_turn();
        self.state.activity = Some(activity::Activity::new());
        self.state.backend_failure = None;
        self.state.status = "Reviewing process results…".into();
        self.run_worker(Worker::continue_processes(agent));
        true
    }
}
