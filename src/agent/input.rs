use super::Agent;
use crate::{
    attachments::Prompt,
    context::Context,
    events::{Event, EventSink},
    json::Value,
    sessions::Stage,
};

/// Context before accepting a turn's first request. Original history stays in
/// the journal when input returns to the composer.
pub struct TurnInput {
    from: usize,
    context: Context,
}

impl Agent {
    pub fn input_checkpoint(&self) -> TurnInput {
        TurnInput {
            from: self.messages.lock().unwrap().len(),
            context: self.context.clone(),
        }
    }

    /// Withdraws only unanswered input. The interface must capture the restored
    /// drafts before saving, so their ownership changes in one checkpoint.
    pub fn return_input(&mut self, input: TurnInput) -> bool {
        let messages = self.messages.lock().unwrap();
        let end = messages.len();
        if input.from >= end
            || messages[input.from..]
                .iter()
                .any(|message| message.get("role").and_then(Value::as_str) != Some("user"))
        {
            return false;
        }
        drop(messages);
        let reported = std::mem::take(&mut self.context.reported);
        self.context = input.context;
        self.context.reported = reported;
        self.context.returned.extend(input.from..end);
        self.context.reset_projection();
        self.instruction_scope.reset();
        self.events.lock().unwrap().push(Value::object([
            ("type", Value::string("turn_returned")),
            ("from_message", Value::number(input.from)),
            ("after_message", Value::number(end)),
        ]));
        true
    }

    /// Adds submitted messages and reports whether the request context changed.
    pub(super) fn accept_input(&mut self, events: &mut impl EventSink) -> Result<bool, String> {
        let prompts = self
            .inbox
            .accept(|prompts, queued| self.append_input(prompts, queued))?;
        if prompts.is_empty() {
            return Ok(false);
        }
        // A selected skill may have been added while the current response ran.
        // Keep earlier skill reads stable, but send current metadata with this input.
        self.refresh_skills_during_turn();
        events.emit(Event::Accepted { prompts })?;
        self.emit_context(events)?;
        Ok(true)
    }

    /// Records accepted messages and the remaining queue in one checkpoint.
    /// A stopping turn accepts nothing, so its pending messages are paused.
    fn append_input(&self, prompts: &[Prompt], queued: Vec<Prompt>) -> Result<(), String> {
        if self.cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        self.refresh_credential_mask()?;
        let before = self.messages.lock().unwrap().len();
        self.messages
            .lock()
            .unwrap()
            .extend(prompts.iter().map(Prompt::message));
        if let Err(error) = self.checkpoint(Stage::Accept(queued)) {
            self.messages.lock().unwrap().truncate(before);
            return Err(error);
        }
        Ok(())
    }
}
