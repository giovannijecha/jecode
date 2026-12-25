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
        let mut index = 0;
        while index < calls.len() {
            if self.cancellation.requested() {
                self.cancel_calls(&calls[index..]);
                return Err("Operation cancelled".into());
            }
            let pending = &calls[index..];
            if let Some((kind, count)) = scheduling::next_batch(pending) {
                let (batch, remaining) = pending.split_at(count);
                self.execute_batch(kind, batch, remaining, events)?;
                index += count;
            } else {
                self.execute_one(&pending[0], &pending[1..], events)?;
                index += 1;
            }
        }
        Ok(())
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

    pub(super) fn execute_one(
        &mut self,
        call: &ToolCall,
        remaining: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        if call.name == "steps" {
            return self.execute_steps(call, remaining, events);
        }
        let clock = Clock::new();
        // The session knows the model's call, not the steps it expands to.
        let pending = self.chain.as_ref().map_or(&call.id, |chain| &chain.id);
        let single = std::slice::from_ref(call);
        if let Err(error) = self.start_calls(Stage::Tool(pending.clone()), single, events) {
            self.cancel_calls(single);
            self.cancel_calls(remaining);
            return Err(error);
        }
        let running = self.collaboration.call();
        let executing = Instant::now();
        let mut outcome = if call.name == "ask_user" {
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
        // The live event, stop decision and saved step must agree on media results.
        if self.chain.is_some() {
            outcome.result = super::steps::step_result(&call.name, outcome.result);
        }
        let result = &outcome.result;
        drop(running);
        self.tool_result(call, result);
        if call.name == "ask_user" {
            self.questions.complete(&call.id);
        }
        self.record_tool_timing(call, timing);
        let change = outcome.change.map(|change| change.redacted(&self.redactor));
        if let Some(change) = &change {
            if let Some(chain) = &mut self.chain {
                chain.changes.push((call.id.clone(), change.clone()));
            } else {
                self.record_tool_change(call, None, change);
            }
        }
        // Between steps the model's call stays pending, so a crash there reports
        // an unknown outcome rather than a call that never started.
        if self.chain.is_none()
            && let Err(error) = self.checkpoint(Stage::ToolFinished)
        {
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

    pub(super) fn record_tool_change(
        &self,
        call: &ToolCall,
        step: Option<&str>,
        change: &crate::file_change::Change,
    ) {
        let after_message = self.messages.lock().unwrap().len();
        let mut event = Value::object([
            ("type", Value::string("tool_change")),
            ("after_message", Value::number(after_message)),
            ("tool_call_id", Value::string(self.redact(&call.id))),
            ("change", change.value()),
        ]);
        if let (Some(step), Value::Object(fields)) = (step, &mut event) {
            fields.insert("step".into(), Value::string(self.redact(step)));
        }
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
mod provider_tests;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
