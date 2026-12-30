//! What the interface does as background processes finish: the wake, the
//! completion receipt and the idle continuation.

use super::{App, Worker, activity, state::Item};
use crate::json::Value;

impl App {
    /// Takes the current conversation's observer while this thread holds the agent.
    pub(super) fn sync_process_observer(&mut self) {
        let Some(agent) = &self.agent else {
            return;
        };
        let current = agent.processes();
        let same = current.same(&self.process_observer);
        // Taken every time: it carries the conversation's current credentials.
        self.process_observer = current;
        if !same {
            self.process_cursor = 0;
            self.watch_processes();
        }
    }

    /// Register the local consumer so background process completions wake an idle UI.
    pub(in crate::tui) fn watch_processes(&self) {
        let waker = self.terminal.as_ref().map(|terminal| terminal.waker());
        self.process_observer
            .on_change(std::sync::Arc::new(move || {
                if let Some(waker) = &waker {
                    waker.wake();
                }
            }));
    }

    /// Shows completed process notices. Reads the observer's own position, so it
    /// never takes anything from the model's delivery.
    pub(in crate::tui) fn poll_processes(&mut self) -> bool {
        self.sync_process_observer();
        let seen = self.process_observer.notices_since(self.process_cursor);
        self.process_cursor = seen.cursor;
        let dirty = !seen.notices.is_empty();
        for notice in seen.notices {
            use crate::tools::processes::Notice;
            let (kind, mut value) = match notice {
                Notice::Root(root) => ("process_root_exited", root.value()),
                Notice::Finished(done) => ("process_finished", done.value()),
            };
            if let Value::Object(fields) = &mut value {
                fields.insert("type".into(), Value::string(kind));
            }
            self.record_process_event(value);
        }
        dirty
    }

    pub(super) fn record_process_event(&mut self, event: Value) {
        let in_turn = self.state.tool_details.active;
        let at = self.state.process_receipt(event.clone());
        if let Err(error) = self.save_process_event(event, at, in_turn) {
            self.warn(&format!("Process result could not be saved: {error}"));
        }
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
                    if !id.starts_with("process:") && !id.starts_with("process-root:") =>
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
            if !events.iter().any(|saved| {
                saved.get("type") == event.get("type")
                    && saved.get("process_id") == event.get("process_id")
            }) {
                events.push(event);
            }
        }
        Ok(())
    }

    pub(in crate::tui) fn process_ready(&self) -> bool {
        self.process_auto_resume
            && self.can_dispatch()
            && self.state.queue.is_empty()
            && self
                .agent
                .as_ref()
                .is_some_and(crate::agent::Agent::can_continue_processes)
    }

    /// Continues an idle conversation when a process ended by itself. The
    /// user's explicit stop, a failed turn, or anything waiting for the user
    /// holds it back; the next request carries the completion either way.
    pub(in crate::tui) fn start_process_continuation(&mut self) -> bool {
        if !self.process_ready() {
            return false;
        }
        let agent = self.hold();
        self.state.begin_tool_turn();
        self.state.activity = Some(activity::Activity::new());
        self.state.backend_failure = None;
        self.state.status = "Reviewing process results…".into();
        self.run_worker(Worker::continue_processes(agent));
        true
    }
}

#[cfg(test)]
mod tests;
