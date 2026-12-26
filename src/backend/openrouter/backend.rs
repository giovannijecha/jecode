//! OpenRouter's implementation of the model and account boundaries.

use super::{Api, OpenRouter};
use crate::attachments::{Inputs, Pool};
use crate::backend::{self, Backend, Service};
use crate::cancel::Cancellation;
use crate::conversation::{self, Origin};
use crate::effort::Effort;
use crate::json::Value;
use crate::redact::Redactor;
use std::sync::Arc;

impl Backend for OpenRouter {
    fn id(&self) -> &'static str {
        "openrouter"
    }
    fn account(&self) -> Option<String> {
        Some(self.api.account.clone())
    }
    fn model(&self) -> &str {
        self.model()
    }
    fn effort(&self) -> Effort {
        self.effort()
    }
    fn set_effort(&mut self, effort: Effort) {
        self.set_effort(effort);
    }
    fn maintenance_effort(&self, requested: Effort) -> Effort {
        if self
            .efforts
            .as_ref()
            .is_some_and(|efforts| efforts.contains(&requested))
        {
            requested
        } else {
            Effort::Default
        }
    }
    fn set_delegation(&mut self, enabled: bool) {
        self.delegation = enabled;
    }
    fn inputs(&self) -> Inputs {
        self.inputs()
    }
    fn limits(&mut self) -> Result<Option<backend::Limits>, backend::Failure> {
        self.limits()
    }
    fn known_limits(&self) -> Option<backend::Limits> {
        self.known_limits()
    }
    fn sample(
        &self,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(backend::Update) -> Result<(), String>,
    ) -> Result<backend::Completion, backend::Failure> {
        self.sample_with_effort(
            self.effort(),
            messages,
            with_tools,
            output_tokens,
            pool,
            emit,
        )
    }
    fn sample_with_effort(
        &self,
        effort: Effort,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(backend::Update) -> Result<(), String>,
    ) -> Result<backend::Completion, backend::Failure> {
        let origin = Origin::with_account(self.id(), self.model(), self.account());
        let retention = backend::CacheRetention::requested(messages);
        let projected: Vec<_> = messages
            .iter()
            .map(|message| {
                let mut projected = conversation::project(message, &origin);
                if let Value::Object(fields) = &mut projected {
                    fields.remove("jecode_request_state");
                    fields.remove("jecode_cache_prefix");
                    fields.remove(crate::tools::schema::INSPECT);
                    fields.remove(crate::tools::schema::ASK_USER);
                    fields.remove(crate::tools::NO_BROWSER);
                    fields.remove(backend::retention::MARKER);
                }
                projected
            })
            .collect();
        let projected = super::calls::request(projected).map_err(backend::Failure::from)?;
        let request = super::attachments::materialize(projected, pool, self.inputs())
            .map_err(backend::Failure::from)?;
        let mut forward = |update| emit(update);
        let mut completion = self.sample_owned(
            request,
            effort,
            with_tools
                .then(|| crate::tools::advertised_definitions(self.delegation, messages.first())),
            output_tokens,
            retention,
            &mut forward,
        )?;
        super::calls::response(&mut completion.message, &completion.calls);
        if let Err(error) = super::annotations::store(&mut completion.message, pool) {
            if let Value::Object(fields) = &mut completion.message {
                fields.remove("annotations");
            }
            completion.postprocess_error =
                Some(format!("Could not store PDF annotations: {error}"));
        }
        conversation::stamp(&mut completion.message, &origin);
        Ok(completion)
    }
    fn redactor(&self) -> Redactor {
        self.redactor()
    }
    fn set_cancellation(&mut self, cancellation: Cancellation) {
        self.set_cancellation(cancellation);
    }
    fn set_conversation(&mut self, id: Option<String>) {
        self.set_conversation(id);
    }
    fn services(&self) -> backend::Services {
        backend::Services::from_service(self.api())
    }
    fn prepare_turn(&mut self) -> Result<Option<backend::Limits>, backend::Failure> {
        if self.api.cancellation.requested() {
            return Err(backend::Failure::from("Operation cancelled"));
        }
        self.limits()
    }
    #[cfg(test)]
    fn fixture_limits(&mut self, context: usize, output: Option<usize>) {
        self.fixture_limits(context, output);
    }
    #[cfg(test)]
    fn fixture_unknown_limits(&mut self) {
        self.fixture_unknown_limits();
    }
}

impl Service for Api {
    fn id(&self) -> &'static str {
        "openrouter"
    }
    fn account(&self) -> Option<String> {
        Some(self.account.clone())
    }
    fn with_credential(&self, key: String) -> Result<Arc<dyn Service>, String> {
        Ok(Arc::new(self.clone().with_key(key)?))
    }
    fn with_cancellation(&self, cancellation: Cancellation) -> Arc<dyn Service> {
        Arc::new(self.clone().with_cancellation(cancellation))
    }
    fn catalog(&self) -> Result<Vec<backend::Model>, String> {
        self.catalog()
    }
    fn models(&self, query: &str) -> Result<Vec<backend::Model>, String> {
        self.models(query)
    }
    fn check_credential(&self) -> Result<(), String> {
        self.check_key()
    }
    fn redactor(&self) -> Redactor {
        self.redactor()
    }
    fn create(&self, model: String) -> Result<Box<dyn Backend>, String> {
        Ok(Box::new(OpenRouter::with_api(self.clone(), model)?))
    }
}
