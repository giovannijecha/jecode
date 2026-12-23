#[cfg(test)]
use crate::backend::openrouter::OpenRouter;
use crate::backend::{Backend, ToolCall};
use crate::cancel::Cancellation;
use crate::effort::Effort;
use crate::events::{Event, EventSink};
use crate::export::{Archive, Messages};
use crate::json::Value;
use crate::tools::Tools;
pub use retraction::TurnInput;
use std::sync::{Arc, Mutex, atomic::AtomicU8};

pub struct Agent {
    client: Box<dyn Backend>,
    accounts: std::collections::BTreeMap<String, crate::backend::Services>,
    tools: Tools,
    messages: Messages,
    cancellation: Cancellation,
    compatible_from: usize,
    redactor: crate::redact::Redactor,
    events: Messages,
    persistence: Option<crate::sessions::Handle>,
    prepared: Option<crate::attachments::Prompt>,
    context: crate::context::Context,
    /// User preference, not session state: resumed conversations use the current value.
    auto_compact: Arc<AtomicU8>,
    /// User preference: whether Claude prompt caches last an hour.
    cache_retention: Arc<std::sync::atomic::AtomicBool>,
    project_instructions: String,
    skills: crate::skills::Library,
    used_skills: std::collections::BTreeSet<String>,
    inbox: crate::inbox::Inbox,
    /// Saved per-model routing; `None` leaves routing unset.
    routing_preferences:
        Option<std::collections::BTreeMap<(String, String), crate::backend::Routing>>,
    charges: Mutex<crate::backend::Charges>,
    collaboration: crate::collaboration::Observer,
    questions: crate::ask::Observer,
    goals: crate::goal::Observer,
    goal_turn: goal::Turn,
    modes: crate::mode::Modes,
    child: bool,
    process_resume: processes::Resume,
    /// Generate a title after the first request (`name_sessions`).
    naming: bool,
    naming_task: Option<naming::Task>,
    instruction_scope: project_instructions::Scope,
    collaboration_seen: usize,
    /// The `steps` call now running; its steps' results collect here.
    chain: Option<steps::Chain>,
    /// A collaborator's main conversation, for provider cache affinity.
    parent_conversation: Option<String>,
}

impl Agent {
    #[cfg(test)]
    fn fixture_capacity(&self, headroom: usize, auto_percent: u8) -> usize {
        // Keep fixture budgets relative to native prompt/tool overhead, not
        // to the conversation whose compaction the test exercises.
        // The caller can already hold the conversation's history lock.
        let initial = self.initial_system_message();
        let environment = self.environment();
        let system = self.current_system_message_for(&[initial], environment.mode);
        let fixed = system.encode().len()
            + crate::tools::encoded_size_for(!self.child, Some(&system))
            + self
                .request_environment_for(&environment, &[], &self.context)
                .len();
        crate::context::Context::default()
            .estimate_bytes(fixed + headroom)
            .saturating_mul(100)
            .div_ceil(usize::from(auto_percent))
    }

    #[cfg(test)]
    pub fn new<B: Backend + 'static>(client: B, tools: Tools) -> Self {
        // General test fixtures exercise unrestricted tool execution.
        let mut agent = Self::with_backend(Box::new(client), tools);
        agent.modes.set_default(crate::mode::Mode::Full);
        agent.modes.set(crate::mode::Mode::Full).unwrap();
        agent.clear();
        agent
    }

    pub fn modes(&self) -> crate::mode::Modes {
        self.modes.clone()
    }

    fn bind_modes(&self) {
        if !self.child {
            self.modes.bind(self.archive(), self.persistence.clone());
        }
    }

    pub fn with_backend(mut client: Box<dyn Backend>, tools: Tools) -> Self {
        let cancellation = Cancellation::default();
        client.set_cancellation(cancellation.clone());
        let redactor = client.redactor();
        let mut tools = tools;
        tools.include_credentials(redactor.clone());
        let collaboration = crate::collaboration::Observer::default();
        tools.configure_collaborators(collaboration.clone());
        let mut agent = Self {
            client,
            accounts: std::collections::BTreeMap::new(),
            tools,
            messages: Arc::new(Mutex::new(Vec::new())),
            cancellation,
            compatible_from: 0,
            redactor,
            events: Arc::new(Mutex::new(Vec::new())),
            persistence: None,
            prepared: None,
            context: crate::context::Context::default(),
            auto_compact: Arc::new(AtomicU8::new(crate::context::AUTO_COMPACT_DEFAULT)),
            cache_retention: Arc::new(std::sync::atomic::AtomicBool::new(
                crate::backend::CacheRetention::default() == crate::backend::CacheRetention::Long,
            )),
            project_instructions: String::new(),
            skills: crate::skills::Library::default(),
            used_skills: std::collections::BTreeSet::new(),
            inbox: crate::inbox::Inbox::default(),
            routing_preferences: None,
            charges: Mutex::default(),
            collaboration,
            questions: crate::ask::Observer::default(),
            goals: crate::goal::Observer::default(),
            goal_turn: goal::Turn::default(),
            modes: crate::mode::Modes::default(),
            child: false,
            process_resume: processes::Resume::Automatic,
            naming: false,
            naming_task: None,
            instruction_scope: project_instructions::Scope::default(),
            collaboration_seen: 0,
            chain: None,
            parent_conversation: None,
        };
        agent.register_backend(agent.client.services());
        agent.clear();
        agent
    }

    pub fn model(&self) -> &str {
        self.client.model()
    }

    pub fn effort(&self) -> Effort {
        self.client.effort()
    }

    pub fn set_effort(&mut self, effort: Effort) {
        if effort != self.effort() {
            self.context.summary_output_tokens = 0;
        }
        self.client.set_effort(effort);
    }

    pub fn redact(&self, text: &str) -> String {
        self.redactor.text(text)
    }

    pub fn redactor(&self) -> crate::redact::Redactor {
        self.redactor.clone()
    }

    #[cfg(test)]
    pub fn replace_client<B: Backend + 'static>(&mut self, client: B) {
        self.replace_backend(Box::new(client)).unwrap();
    }

    /// A different model takes its saved routing preference, or Auto; the
    /// same model keeps the conversation's routing.
    pub fn set_model(&mut self, model: String) -> Result<(), String> {
        if model != self.model() {
            let mut next = self.services().create(model)?;
            next.set_effort(self.effort());
            self.install_backend(next, false)?;
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.clear_with_system(self.initial_system_message());
    }

    fn clear_with_system(&mut self, system: Value) {
        *self.charges.lock().unwrap() = crate::backend::Charges::default();
        self.project_instructions.clear();
        self.instruction_scope.reset();
        self.used_skills.clear();
        self.prepared = None;
        self.context = crate::context::Context::default();
        self.compatible_from = 0;
        self.events.lock().unwrap().clear();
        *self.messages.lock().unwrap() = vec![system];
    }

    pub fn archive(&self) -> Archive {
        Archive {
            backend: self.backend_id().into(),
            model: self.model().into(),
            directory: self.tools.root().to_path_buf(),
            messages: Arc::clone(&self.messages),
            redactor: self.redactor.clone(),
            effort: self.effort().name().into(),
            events: Arc::clone(&self.events),
        }
    }

    pub fn cancellation(&self) -> Cancellation {
        self.cancellation.clone()
    }

    pub fn collaboration(&self) -> crate::collaboration::Observer {
        self.collaboration.clone()
    }

    pub fn questions(&self) -> crate::ask::Observer {
        self.questions.clone()
    }

    /// Prompts submitted while this agent works; ordinary messages join the active turn.
    pub fn inbox(&self) -> crate::inbox::Inbox {
        self.inbox.clone()
    }

    pub fn run_turn(
        &mut self,
        prompt: impl Into<crate::attachments::Prompt>,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let prompt = prompt.into();
        let mut partial = String::new();
        let observer = self.collaboration();
        let _turn = observer.turn();
        let mut receipt_cursor = observer.events_since(0).0;
        let mut result = self.turn(&prompt, &mut |event| {
            let (next, receipts) = observer.events_since(receipt_cursor);
            receipt_cursor = next;
            for receipt in receipts {
                events.emit(Event::Collaboration { event: receipt })?;
            }
            match &event {
                Event::Streaming { text } => partial = text.clone(),
                Event::Message { .. }
                | Event::Waiting { .. }
                | Event::Recovering { .. }
                | Event::RequestDiscarded => partial.clear(),
                _ => {}
            }
            events.emit(event)
        });
        let (_, receipts) = observer.events_since(receipt_cursor);
        for receipt in receipts {
            if let Err(error) = events.emit(Event::Collaboration { event: receipt }) {
                if result.is_ok() {
                    result = Err(error);
                }
                break;
            }
        }
        if self.questions.is_suspended() {
            return self.checkpoint(crate::sessions::Stage::Preserve);
        }
        if let Err(error) = &result {
            self.record_turn_error(error, &partial);
        }
        let saved = self.checkpoint(crate::sessions::Stage::Ready);
        if result.is_ok()
            && let Err(error) = &saved
        {
            self.record_turn_error(error, "");
            let _ = self.checkpoint(crate::sessions::Stage::Ready);
        }
        let naming = if self.cancellation.requested() {
            self.stop_naming()
        } else {
            Ok(())
        };
        naming::finish_result(result.and(saved), naming)
    }

    fn turn(
        &mut self,
        prompt: &crate::attachments::Prompt,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        if self.prepared.as_ref() != Some(prompt) {
            self.prepare_turn(prompt)?;
        }
        self.prepared = None;
        self.drive_turn(events)
    }

    fn drive_requests(&mut self, events: &mut impl EventSink) -> Result<(), String> {
        // Endpoint refresh may wait on the network. Run it here on the
        // execution worker, not while the TUI prepares the submitted prompt.
        *self.charges.lock().unwrap() = crate::backend::Charges::default();
        let limits = self.model_limits(events)?;
        self.emit_context(events)?;
        loop {
            if self.cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            let completion = self.next_completion(limits, events)?;
            let mut message = completion.message;
            crate::conversation::record_output_tokens(
                &mut message,
                completion
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.output_tokens),
            );
            crate::conversation::record_context_from(&mut message, self.context.from);
            {
                let mut messages = self.messages.lock().unwrap();
                if completion
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.input_tokens)
                    .is_some_and(|tokens| tokens > 0)
                {
                    self.context.output_message = Some(messages.len());
                }
                messages.push(message);
            }
            if let Err(error) = self.checkpoint(crate::sessions::Stage::Completion) {
                self.cancel_calls(&completion.calls);
                return Err(error);
            }
            let shown = if completion.text.is_empty() {
                Ok(())
            } else {
                events.emit(Event::Message {
                    text: self.redact(&completion.text),
                })
            };
            if let Err(error) = shown.and_then(|()| self.emit_context(events)) {
                self.cancel_calls(&completion.calls);
                return Err(error);
            }
            if let Some(error) = completion.postprocess_error {
                self.cancel_calls(&completion.calls);
                return Err(error);
            }
            if completion.calls.is_empty() {
                // A process that ended meanwhile is news the answer did not have.
                if self.accept_input(events)?
                    || self.can_continue_processes()
                    || (self.goal_turn.revision.is_some() && self.can_continue_collaboration())
                {
                    continue;
                }
                return Ok(());
            }
            self.execute_calls(&completion.calls, events)?;
            if self.goal_turn.reported {
                return Ok(());
            }
        }
    }

    fn tool_result(&mut self, call: &ToolCall, result: &Value) {
        self.used_skills
            .extend(skills::delivered(result).map(str::to_owned));
        if let Some(chain) = &mut self.chain {
            chain.results.push((call.name.clone(), result.clone()));
            return;
        }
        let mut message = Value::object([
            ("role", Value::string("tool")),
            ("tool_call_id", Value::string(&call.id)),
            (
                "content",
                Value::string(self.redactor.value(result).encode()),
            ),
        ]);
        // Persist the flag with the result so signed request prefixes replay identically.
        if steps::result_failed(&call.name, result)
            && let Value::Object(fields) = &mut message
        {
            fields.insert("is_error".into(), Value::Bool(true));
        }
        self.messages.lock().unwrap().push(message);
    }

    fn cancel_calls(&mut self, calls: &[ToolCall]) {
        for call in calls {
            self.tool_result(
                call,
                &Value::object([
                    (
                        "error",
                        Value::string("Tool was not executed because the turn was interrupted"),
                    ),
                    ("outcome", Value::string("not_executed")),
                ]),
            );
        }
    }

    pub fn record_local(&self, command: &str, result: &str) {
        self.record_local_details(command, result, "notice", &[]);
    }

    pub fn record_local_details(
        &self,
        command: &str,
        result: &str,
        kind: &str,
        details: &[(String, String)],
    ) {
        let event = self.local_details_event(command, result, kind, details);
        self.events.lock().unwrap().push(event);
    }

    fn local_details_event(
        &self,
        command: &str,
        result: &str,
        kind: &str,
        details: &[(String, String)],
    ) -> Value {
        let after_message = self.messages.lock().unwrap().len();
        Value::object([
            ("type", Value::string("local_command")),
            ("command", Value::string(self.redact(command))),
            ("result", Value::string(self.redact(result))),
            ("kind", Value::string(kind)),
            (
                "details",
                Value::Array(
                    details
                        .iter()
                        .map(|(key, value)| {
                            Value::Array(vec![
                                Value::string(self.redact(key)),
                                Value::string(self.redact(value)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("model", Value::string(self.model())),
            ("effort", Value::string(self.effort().name())),
            ("after_message", Value::number(after_message)),
        ])
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.stop_naming();
        self.collaboration.stop_all();
        self.tools.stop_processes();
    }
}

mod ask;
mod backend;
mod collaboration;
mod compaction;
mod continuation;
mod environment;
mod execution;
mod goal;
pub(crate) use goal::goal_summary;
mod history;
mod input;
mod lifecycle;
#[cfg(test)]
mod mode_tests;
mod naming;
mod persistence;
mod processes;
mod project_instructions;
mod projection;
pub(crate) mod read_paths;
mod recovery;
mod retraction;
mod routing;
mod skills;
pub(crate) mod steps;
mod streaming;
mod summary;
mod temporary;
mod timing;
mod todo;

#[cfg(test)]
mod attachment_tests;
#[cfg(test)]
mod backend_tests;
#[cfg(test)]
mod browser_tests;
#[cfg(test)]
mod compaction_tests;
#[cfg(test)]
mod context_estimate_tests;
#[cfg(test)]
mod context_measurement_tests;
#[cfg(test)]
mod context_status_tests;
#[cfg(test)]
mod context_tests;
#[cfg(test)]
mod delete_tests;
#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod instruction_tests;
#[cfg(test)]
mod large_request_tests;
#[cfg(test)]
mod local_read_tests;
#[cfg(test)]
mod long_work_tests;
#[cfg(test)]
mod multi_edit_tests;
#[cfg(test)]
mod naming_tests;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod process_delivery_tests;
#[cfg(test)]
mod process_tests;
#[cfg(test)]
mod projection_tests;
#[cfg(test)]
mod provider_usage_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod request_timing_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod skills_tests;
#[cfg(test)]
mod summary_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod thinking_prefix_tests;
