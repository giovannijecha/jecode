use super::Agent;
use super::timing::Clock;
use crate::{
    backend::ToolCall,
    events::{Event, EventSink, tool_summary},
    json::Value,
    sessions::Stage,
    tools::Execution,
};
use std::time::Instant;

mod parallel;
mod scheduling;
#[cfg(test)]
use crate::json;
use scheduling::Prepared;

#[cfg(test)]
use scheduling::parallel_call;

impl Agent {
    pub(super) fn execute_calls(
        &mut self,
        calls: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let mut pending = calls.iter().map(Prepared::new).peekable();
        let mut wave = Vec::new();
        let mut remaining = calls;
        while !remaining.is_empty() {
            if self.cancellation.requested() {
                self.cancel_calls(remaining);
                return Err("Operation cancelled".into());
            }
            let first = pending.next().expect("one prepared entry per pending call");
            let parallel = match first.parallel() {
                Ok(parallel) => parallel,
                Err(reason) => {
                    remaining = &remaining[1..];
                    self.skip_call(&first, remaining, reason, events)?;
                    continue;
                }
            };
            wave.push(first);
            if parallel {
                scheduling::fill_wave(&mut wave, &mut pending);
            }
            remaining = &remaining[wave.len()..];
            if parallel && wave.len() > 1 {
                self.execute_batch(&wave, remaining, events)?;
            } else {
                self.execute_one(&wave[0], remaining, events)?;
            }
            wave.clear();
        }
        Ok(())
    }

    /// A skipped call needs a native answer but never enters the started
    /// checkpoint: recovery must not mistake it for a possible side effect.
    fn skip_call(
        &mut self,
        prepared: &Prepared<'_>,
        remaining: &[ToolCall],
        reason: &str,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let result = Value::object([
            ("outcome", Value::string("not_executed")),
            ("error", Value::string(reason)),
        ]);
        self.tool_result(prepared.call, &result);
        let shown = self
            .checkpoint(Stage::ToolFinished)
            .and_then(|()| events.emit(self.started_event(prepared)))
            .and_then(|()| events.emit(self.finished_event(prepared.call, &result)))
            .and_then(|()| self.emit_context(events));
        if shown.is_err() {
            self.cancel_calls(remaining);
        }
        shown
    }

    fn start_calls(
        &self,
        stage: Stage,
        calls: &[Prepared<'_>],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        self.checkpoint(stage)?;
        for call in calls {
            events.emit(self.started_event(call))?;
            // A start event can itself request cancellation, including when
            // only one call is left after a full wave.
            if self.cancellation.requested() {
                return Err("Operation cancelled".into());
            }
        }
        Ok(())
    }

    fn execute_one(
        &mut self,
        prepared: &Prepared<'_>,
        remaining: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let clock = Clock::new();
        let call = prepared.call;
        let single = std::slice::from_ref(prepared);
        if let Err(error) = self.start_calls(Stage::Tool(call.id.clone()), single, events) {
            self.cancel_calls(std::slice::from_ref(call));
            self.cancel_calls(remaining);
            return Err(error);
        }
        let running = self.collaboration.call();
        let executing = Instant::now();
        let outcome =
            self.execute_tool_with_change(&call.name, &prepared.arguments, self.modes.current());
        let timing = clock.finish(executing);
        let result = &outcome.result;
        drop(running);
        self.tool_result(call, result);
        self.record_tool_timing(call, timing);
        let change = outcome.change.map(|change| change.redacted(&self.redactor));
        if let Some(change) = &change {
            self.record_tool_change(call, change);
        }
        if let Err(error) = self.checkpoint(Stage::ToolFinished) {
            self.cancel_calls(remaining);
            return Err(error);
        }
        if let Some(change) = change
            && let Err(error) = events.emit(Event::ToolChanged {
                id: self.redact(&call.id),
                change,
            })
        {
            self.cancel_calls(remaining);
            return Err(error);
        }
        if let Err(error) = events
            .emit(self.finished_event(call, result))
            .and_then(|()| self.emit_context(events))
        {
            self.cancel_calls(remaining);
            return Err(error);
        }
        Ok(())
    }

    fn started_event(&self, prepared: &Prepared<'_>) -> Event {
        let call = prepared.call;
        let mut arguments = self.redactor.value(&prepared.arguments);
        crate::conversation::sanitize_tool_arguments(&call.name, &mut arguments);
        if call.name == "agent"
            && let Value::Object(fields) = &mut arguments
        {
            // Object keys are masked too. Replace the event field under the
            // same name instead of leaving a caller-supplied number behind.
            let key = self.redact("display_number");
            fields.remove(&key);
            if let Some(id) = prepared.arguments.get("id").and_then(Value::as_str)
                && let Some(number) = self.collaboration.display_number(id)
            {
                fields.insert(key, Value::number(number));
            }
        }
        Event::ToolStarted {
            id: self.redact(&call.id),
            name: self.redact(&call.name),
            arguments,
        }
    }

    fn record_tool_change(&self, call: &ToolCall, change: &crate::file_change::Change) {
        let after_message = self.messages.lock().unwrap().len();
        let event = Value::object([
            ("type", Value::string("tool_change")),
            ("after_message", Value::number(after_message)),
            ("tool_call_id", Value::string(self.redact(&call.id))),
            ("change", change.value()),
        ]);
        self.events.lock().unwrap().push(event);
    }

    pub(super) fn finished_event(&self, call: &ToolCall, result: &Value) -> Event {
        let result = self.redactor.value(result);
        Event::ToolFinished {
            id: self.redact(&call.id),
            name: self.redact(&call.name),
            summary: self.redact(&tool_summary(&call.name, &result)),
            result,
        }
    }
}

#[cfg(test)]
mod provider_tests;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
