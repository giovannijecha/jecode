use super::Agent;
use crate::{
    backend::{Backend, Charges, Services, Usage},
    conversation::Origin,
    effort::Effort,
    json::Value,
    sessions::Stage,
};

#[derive(Default)]
pub(super) struct Accounting {
    charges: Charges,
    usage: Option<TurnUsage>,
}

/// One total per counter, only when every request reported it. Cache reads
/// are part of input, not additional tokens. Cache writes are not reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TurnUsage {
    pub input: Option<usize>,
    pub output: Option<usize>,
    pub cached: Option<usize>,
}

impl Accounting {
    pub(super) fn include(&mut self, usage: Usage, charges: Option<&Charges>) {
        if let Some(charges) = charges {
            self.charges.include(charges);
        }
        let totals = self.usage.get_or_insert(TurnUsage {
            input: Some(0),
            output: Some(0),
            cached: Some(0),
        });
        let add = |total: Option<usize>, count: Option<usize>| total?.checked_add(count?);
        totals.input = add(totals.input, usage.input_tokens);
        totals.output = add(totals.output, usage.output_tokens);
        let reads = usage
            .cached_tokens
            .filter(|&cached| usage.input_tokens.is_some_and(|input| cached <= input));
        totals.cached = add(totals.cached, reads);
    }
}

impl Agent {
    pub fn has_model(&self) -> bool {
        self.client.has_model()
    }

    pub fn needs_configuration(&self) -> bool {
        self.client.needs_configuration()
    }

    pub fn backend_id(&self) -> &'static str {
        self.client.id()
    }

    pub fn has_backend(&self, backend: &str) -> bool {
        self.accounts.contains_key(backend)
    }

    pub fn identity(&self) -> Origin {
        Origin::with_account(self.backend_id(), self.model(), self.client.account())
    }

    pub fn services(&self) -> Services {
        if self.client.needs_configuration()
            && let Some(services) = self.accounts.get(self.backend_id())
        {
            return services.clone();
        }
        self.client.services()
    }

    pub fn register_backend(&mut self, services: Services) {
        self.include_credentials(services.redactor());
        if services.is_configured() {
            self.accounts.insert(services.id().into(), services);
        }
    }

    pub fn include_credentials(&mut self, redactor: crate::redact::Redactor) {
        self.redactor.include(redactor);
        self.tools.include_credentials(self.redactor.clone());
    }

    pub(crate) fn use_account_mask(&mut self, mask: crate::auth::AccountMask) {
        self.include_credentials(mask.redactor());
        self.account_mask = Some(std::sync::Arc::new(mask));
    }

    /// Credentials can be renewed by another Jecode process. Register current
    /// account values before accepting input or handing it to a provider.
    pub(super) fn refresh_credential_mask(&self) -> Result<(), String> {
        if let Some(mask) = &self.account_mask {
            mask.refresh()?;
        }
        Ok(())
    }

    /// Apply model and effort in one checkpoint, without changing defaults.
    pub fn select_model(
        &mut self,
        model: String,
        effort: Effort,
        selected: Option<Services>,
    ) -> Result<(), String> {
        if let Some(services) = selected
            && (self.needs_configuration()
                || services.id() != self.backend_id()
                || services.account() != self.client.account())
        {
            let mut next = services.create(model)?;
            next.set_effort(effort);
            return self.replace_backend(next);
        }
        if model != self.model() {
            let mut next = self.services().create(model)?;
            next.set_effort(effort);
            return self.install_backend(next, false);
        }
        self.select_effort(effort)
    }

    pub fn select_effort(&mut self, effort: Effort) -> Result<(), String> {
        let previous_effort = self.effort();
        if effort == previous_effort {
            return Ok(());
        }
        let previous_budget = self.context.summary_output_tokens;
        self.client.set_effort(effort);
        self.context.summary_output_tokens = 0;
        if let Err(error) = self.checkpoint(Stage::Selection) {
            self.client.set_effort(previous_effort);
            self.context.summary_output_tokens = previous_budget;
            return Err(error);
        }
        Ok(())
    }

    /// Commits a prepared model connection while retaining this conversation's
    /// tools, processes, attachments and complete history.
    pub fn replace_backend(&mut self, next: Box<dyn Backend>) -> Result<(), String> {
        self.install_backend(next, true)
    }

    fn install_backend(
        &mut self,
        mut next: Box<dyn Backend>,
        switch_account: bool,
    ) -> Result<(), String> {
        let previous_identity = self.identity();
        let had_model = self.has_model();
        let identity = Origin::with_account(next.id(), next.model(), next.account());
        let changed = previous_identity != identity;
        let changed_effort = self.effort() != next.effort();
        // Remember replacement credentials before preparation or persistence
        // can produce diagnostics or append newly received history.
        self.redactor.include(next.redactor());
        self.tools.include_credentials(self.redactor.clone());
        next.set_cancellation(self.cancellation.clone());
        next.set_delegation(!self.child);
        next.set_conversation(self.conversation_key());
        if switch_account {
            next.prepare().map_err(|error| self.redact(&error))?;
        }
        let previous_context = self.context.clone();
        let previous_boundary = self.compatible_from;
        let mut recorded = None;
        if changed {
            self.compatible_from = self.messages.lock().unwrap().len();
            self.context.reset_usage();
            if had_model {
                let event = Value::object([
                    ("type", Value::string("backend_changed")),
                    ("from_backend", Value::string(previous_identity.backend)),
                    ("from_model", Value::string(previous_identity.model)),
                    ("backend", Value::string(&identity.backend)),
                    ("model", Value::string(&identity.model)),
                    ("after_message", Value::number(self.compatible_from)),
                ]);
                self.events.lock().unwrap().push(event.clone());
                recorded = Some(event);
            }
        }
        if changed || changed_effort {
            self.context.summary_output_tokens = 0;
        }
        let previous = std::mem::replace(&mut self.client, next);
        if let Err(error) = self.checkpoint(Stage::Selection) {
            self.client = previous;
            self.context = previous_context;
            self.compatible_from = previous_boundary;
            if let Some(event) = &recorded {
                self.withdraw_event(event);
            }
            return Err(error);
        }
        if switch_account {
            self.register_backend(self.client.services());
        }
        Ok(())
    }

    /// Consume the facts once, including billed failures. A later turn may
    /// fail before its first request and must not report a previous charge.
    pub(crate) fn take_charge_summary(&mut self) -> Option<String> {
        self.take_turn_summary().1
    }

    pub(crate) fn take_turn_summary(&mut self) -> (Option<TurnUsage>, Option<String>) {
        let Accounting { charges, usage } = std::mem::take(self.accounting.get_mut().unwrap());
        let description = charges
            .describe()
            .map(|text| self.redact(&text).replace(char::is_control, " "));
        (usage, description)
    }

    #[cfg(test)]
    pub fn charges(&self) -> crate::backend::Charges {
        self.accounting.lock().unwrap().charges.clone()
    }

    /// Collaborators send the main conversation's key: they share most of its
    /// request prefix, so the provider can reuse its cache.
    pub(super) fn conversation_key(&self) -> Option<String> {
        self.parent_conversation
            .clone()
            .or_else(|| self.persistence.as_ref().map(crate::sessions::Handle::id))
    }
}
