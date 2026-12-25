use super::Agent;
use super::timing::Clock;
use crate::{
    backend::ToolCall,
    events::{Event, EventSink, tool_summary},
    json::{self, Value},
    sessions::Stage,
    tools::Execution,
};
use std::time::Instant;

mod parallel;
mod scheduling;

#[cfg(test)]
use scheduling::parallel_call;

impl Agent {
    pub(super) fn execute_calls(
        &mut self,
        calls: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        // The dependency lasts for this response only. A logical group can span
        // several bounded waves, including a final singleton.
        let mut previous = None;
        let mut succeeded = false;
        let mut pending = calls;
        while let Some((call, rest)) = pending.split_first() {
            if self.cancellation.requested() {
                self.cancel_calls(pending);
                return Err("Operation cancelled".into());
            }
            use scheduling::Schedule;
            let schedule = scheduling::schedule(call);
            let reason = match &schedule {
                Err(error) => Some(error.as_str()),
                Ok(Schedule::AfterSuccess) if !succeeded => {
                    Some("No successful preceding operation or group in this response")
                }
                _ => None,
            };
            if let Some(reason) = reason {
                self.skip_call(call, rest, reason, events)?;
                succeeded = false;
                previous = None;
                pending = rest;
                continue;
            }
            if let Ok(Schedule::Group(kind)) = schedule {
                let size = scheduling::wave_size(pending, kind);
                let (wave, remaining) = pending.split_at(size);
                let passed = if size == 1 {
                    self.execute_one(call, rest, events)?
                } else {
                    self.execute_batch(kind, wave, remaining, events)?
                };
                succeeded = passed && (previous != Some(kind) || succeeded);
                previous = Some(kind);
                pending = remaining;
            } else {
                succeeded = self.execute_one(call, rest, events)?;
                previous = None;
                pending = rest;
            }
        }
        Ok(())
    }

    /// A skipped call needs a native answer but never enters the started
    /// checkpoint: recovery must not mistake it for a possible side effect.
    fn skip_call(
        &mut self,
        call: &ToolCall,
        remaining: &[ToolCall],
        reason: &str,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let result = Value::object([
            ("outcome", Value::string("not_executed")),
            ("error", Value::string(reason)),
        ]);
        self.tool_result(call, &result);
        let shown = self
            .checkpoint(Stage::ToolFinished)
            .and_then(|()| events.emit(self.started_event(call)))
            .and_then(|()| events.emit(self.finished_event(call, &result)))
            .and_then(|()| self.emit_context(events));
        if shown.is_err() {
            self.cancel_calls(remaining);
        }
        shown
    }

    fn start_calls(
        &self,
        stage: Stage,
        calls: &[ToolCall],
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
        call: &ToolCall,
        remaining: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<bool, String> {
        let clock = Clock::new();
        let single = std::slice::from_ref(call);
        if let Err(error) = self.start_calls(Stage::Tool(call.id.clone()), single, events) {
            self.cancel_calls(single);
            self.cancel_calls(remaining);
            return Err(error);
        }
        let running = self.collaboration.call();
        let executing = Instant::now();
        let outcome = if call.name == "ask_user" {
            Execution {
                result: self.ask_tool(call, events),
                change: None,
            }
        } else {
            self.execute_tool_with_change(call, self.modes.current())
        };
        if call.name == "ask_user" && self.questions.is_suspended() {
            // The question resumes alone; later calls in the turn never ran.
            self.cancel_calls(remaining);
            return Err("Question saved for resume".into());
        }
        let timing = clock.finish(executing);
        let result = &outcome.result;
        drop(running);
        self.tool_result(call, result);
        if call.name == "ask_user" {
            self.questions.complete(&call.id);
        }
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
        Ok(crate::conversation::outcome::succeeded(call, result))
    }

    pub(super) fn started_event(&self, call: &ToolCall) -> Event {
        let mut arguments =
            json::parse(&call.arguments).unwrap_or_else(|_| Value::string(&call.arguments));
        if call.name == "agent"
            && let Value::Object(fields) = &mut arguments
        {
            fields.remove("display_number");
        }
        if call.name == "agent"
            && let Some(id) = arguments.get("id").and_then(Value::as_str)
            && let Some(number) = self.collaboration.display_number(id)
            && let Value::Object(fields) = &mut arguments
        {
            // This copy is only for presentation; the model's call keeps its ID.
            fields.insert("display_number".into(), Value::number(number));
        }
        Event::ToolStarted {
            id: self.redact(&call.id),
            name: self.redact(&call.name),
            arguments: self.redactor.value(&arguments),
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
        Event::ToolFinished {
            id: self.redact(&call.id),
            name: self.redact(&call.name),
            summary: self.redact(&tool_summary(&call.name, result)),
            result: self.redactor.value(result),
        }
    }
}

#[cfg(test)]
mod dependencies;
#[cfg(test)]
mod provider_tests;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
