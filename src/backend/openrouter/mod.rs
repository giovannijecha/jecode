pub(crate) mod annotations;
pub(crate) mod attachments;
mod cache;
mod calls;
mod failure;
mod models;
mod served;
mod stream;
mod transport;

pub use crate::backend::{
    Completion, Failure, FailureKind, Limits, ToolCall, Update, validate_model,
};

use crate::attachments::{Inputs, Pool};
use crate::backend::{self, Backend, Service};
use crate::cancel::Cancellation;
use crate::conversation::{self, Origin};
use crate::effort::Effort;
use crate::json::Value;
use crate::redact::Redactor;
use std::sync::Arc;

const BASE_URL: &str = "https://openrouter.ai/api/v1";
#[cfg(test)]
pub(super) const CREDENTIAL_ENV: &[&str] = &["OPENROUTER_API_KEY"];

#[derive(Clone)]
pub struct Api {
    api_key: String,
    account: String,
    base_url: String,
    cancellation: Cancellation,
}

pub struct OpenRouter {
    api: Api,
    model: String,
    effort: Effort,
    limits: Option<Option<Limits>>,
    /// Exact model effort capabilities from the already fetched catalog.
    efforts: Option<Vec<Effort>>,
    /// The model's input modalities from the catalog; None when unknown.
    inputs: Option<Vec<String>>,
    session_id: Option<String>,
    delegation: bool,
}

pub fn validate_key(key: &str) -> Result<(), String> {
    crate::backend::validate_api_key("OpenRouter", key)
}

impl Api {
    pub fn new(api_key: String) -> Result<Self, String> {
        validate_key(&api_key)?;
        let cancellation = Cancellation::default();
        let account = crate::auth::key_scope(&api_key)?;
        Ok(Self {
            api_key,
            account,
            base_url: BASE_URL.into(),
            cancellation,
        })
    }

    /// A loopback endpoint starts with unbounded limits; OpenRouter limits
    /// are looked up per model.
    fn initial_limits(&self) -> Option<Option<Limits>> {
        self.base_url
            .starts_with("http://127.0.0.1:")
            .then_some(Some(Limits::new(usize::MAX, None)))
    }

    pub fn redact(&self, text: &str) -> String {
        self.redactor().text(text)
    }

    pub fn redactor(&self) -> Redactor {
        Redactor::new(self.api_key.clone())
    }

    pub fn check_key(&self) -> Result<(), String> {
        let response = self.request("GET", "/key", None)?;
        if !matches!(response.get("data"), Some(Value::Object(_))) {
            return Err("OpenRouter returned an invalid key response".into());
        }
        Ok(())
    }

    pub fn with_cancellation(mut self, cancellation: Cancellation) -> Self {
        self.cancellation = cancellation;
        self
    }
    #[cfg(test)]
    pub fn with_key(mut self, key: String) -> Result<Self, String> {
        validate_key(&key)?;
        self.account = crate::auth::key_scope(&key)?;
        self.api_key = key;
        Ok(self)
    }

    #[cfg(test)]
    pub fn fixture(endpoint: &str) -> Self {
        assert!(endpoint.starts_with("http://127.0.0.1:"));
        static ACCOUNT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        Self {
            api_key: "isolated-fixture-key".into(),
            account: ACCOUNT
                .get_or_init(|| crate::auth::key_scope("isolated-fixture-key").unwrap())
                .clone(),
            base_url: endpoint.trim_end_matches("/chat/completions").into(),
            cancellation: Cancellation::default(),
        }
    }
}

impl OpenRouter {
    #[cfg(test)]
    pub fn api(&self) -> Api {
        self.api.clone()
    }

    #[cfg(test)]
    pub fn new(api_key: String, model: String) -> Result<Self, String> {
        Self::with_api(Api::new(api_key)?, model)
    }

    pub fn with_api(api: Api, model: String) -> Result<Self, String> {
        validate_model(&model)?;
        Ok(Self {
            limits: api.initial_limits(),
            api,
            model,
            effort: Effort::Default,
            efforts: None,
            inputs: None,
            session_id: None,
            delegation: true,
        })
    }

    /// Whether the model takes an input modality such as "image" or "file";
    /// None until the catalog has been read or when the model is not listed.
    pub fn accepts(&self, modality: &str) -> Option<bool> {
        self.inputs
            .as_ref()
            .map(|inputs| inputs.iter().any(|input| input == modality))
    }

    #[cfg(test)]
    pub fn fixture_inputs(&mut self, inputs: &[&str]) {
        self.inputs = Some(inputs.iter().map(|input| (*input).to_owned()).collect());
    }

    #[cfg(test)]
    pub fn fixture_efforts(&mut self, efforts: &[Effort]) {
        self.efforts = Some(efforts.to_vec());
    }

    #[cfg(test)]
    pub fn set_model(&mut self, model: String) -> Result<(), String> {
        validate_model(&model)?;
        if model != self.model {
            self.inputs = None;
            self.efforts = None;
            self.limits = self.api.initial_limits();
        }
        self.model = model;
        Ok(())
    }

    #[cfg(test)]
    pub fn complete(&self, messages: &[Value]) -> Result<Completion, String> {
        self.complete_stream(messages, &mut |_| Ok(()))
    }

    #[cfg(test)]
    pub fn complete_stream(
        &self,
        messages: &[Value],
        emit: &mut impl FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, String> {
        self.sample(messages, true, None, emit)
            .map_err(|failure| failure.message)
    }

    #[cfg(test)]
    pub fn sample(
        &self,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        emit: &mut impl FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure> {
        self.sample_owned(
            messages.to_vec(),
            self.effort,
            with_tools
                .then(|| crate::tools::advertised_definitions(self.delegation, messages.first())),
            output_tokens,
            crate::backend::CacheRetention::requested(messages),
            emit,
        )
    }

    fn sample_owned(
        &self,
        mut messages: Vec<Value>,
        effort: Effort,
        catalog: Option<&Value>,
        output_tokens: Option<usize>,
        retention: crate::backend::CacheRetention,
        emit: &mut impl FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure> {
        let has_files = attachments::has_files(&messages);
        let claude_cache = catalog.is_some()
            && self
                .model
                .strip_prefix('~')
                .unwrap_or(&self.model)
                .starts_with("anthropic/claude-");
        // Runtime state keeps its first position, so the whole request is durable.
        if catalog.is_some() && (claude_cache || cache::supports_openai(&self.model)) {
            // Only Claude takes a cache lifetime; OpenAI markers stay plain.
            let marker = cache::marker(if claude_cache {
                retention
            } else {
                crate::backend::CacheRetention::Short
            });
            cache::mark_recent(&mut messages, &marker);
        }
        let mut body = Value::object([
            ("model", Value::string(&self.model)),
            ("messages", Value::Array(messages)),
            ("stream", Value::Bool(true)),
        ]);
        if let Value::Object(fields) = &mut body {
            if let Some(definitions) = catalog {
                let wrapped = definitions
                    .as_array()
                    .unwrap_or(&[])
                    .iter()
                    .cloned()
                    .map(|definition| {
                        Value::object([
                            ("type", Value::string("function")),
                            ("function", definition),
                        ])
                    })
                    .collect();
                fields.insert("tools".into(), Value::Array(wrapped));
            }
            if let Some(tokens) = output_tokens {
                fields.insert("max_completion_tokens".into(), Value::number(tokens));
            }
            if let Some(id) = &self.session_id {
                fields.insert("session_id".into(), Value::string(id));
            }
        }
        if let Some(reasoning) = reasoning_request(effort)
            && let Value::Object(fields) = &mut body
        {
            fields.insert("reasoning".into(), reasoning);
        }
        if has_files && let Value::Object(fields) = &mut body {
            fields.insert("plugins".into(), attachments::plugins(self.accepts("file")));
        }
        let body = body.encode();
        let mut stream = stream::Stream::default();
        emit(Update::Waiting {
            request_bytes: body.len(),
        })
        .map_err(Failure::from)?;
        let response = self
            .api
            .raw("POST", "/chat/completions", Some(&body), &mut |bytes| {
                stream.feed(bytes, emit)
            })
            .map_err(|error| {
                let retry_after = error.retry_after;
                let mut failure = stream.failure.take().unwrap_or(error);
                failure.retry_after = failure.retry_after.or(retry_after);
                failure.charges = stream.report.failure_charges().or(failure.charges);
                self.api.sanitize_failure(failure)
            })?;
        let reported = stream.report.failure_charges();
        stream.finish(&response).map_err(|error| {
            // Only a rejected non-streaming response needs a second JSON pass.
            let mut failure = Failure::response(self.api.redact(&error));
            if let Some(charges) = reported {
                failure.charges = Some(charges);
            } else if let Ok(value) = crate::json::parse(&response) {
                if api_error(&value).is_some() {
                    return self.api.failure(&value, 200);
                }
                failure.charges = served::Report::from_response(&value).failure_charges();
            }
            failure
        })
    }

    #[cfg(test)]
    pub fn fixture(endpoint: String) -> Self {
        Self::with_api(Api::fixture(&endpoint), "fixture/model".into()).unwrap()
    }
}

impl Backend for OpenRouter {
    fn id(&self) -> &'static str {
        "openrouter"
    }
    fn account(&self) -> Option<String> {
        Some(self.api.account.clone())
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn effort(&self) -> Effort {
        self.effort
    }
    fn set_effort(&mut self, effort: Effort) {
        self.effort = effort;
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
        Inputs {
            image: self.accepts("image"),
            file: self.accepts("file"),
            retained_views: false,
        }
    }
    fn limits(&mut self) -> Result<Option<Limits>, Failure> {
        self.limits()
    }
    fn known_limits(&self) -> Option<Limits> {
        self.known_limits()
    }
    fn sample(
        &self,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure> {
        self.sample_with_effort(self.effort, messages, with_tools, output_tokens, pool, emit)
    }
    fn sample_with_effort(
        &self,
        effort: Effort,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure> {
        let origin = Origin::with_account(self.id(), &self.model, self.account());
        let retention = backend::CacheRetention::requested(messages);
        let projected: Vec<_> = messages
            .iter()
            .map(|message| {
                let mut projected = conversation::project(message, &origin);
                if let Value::Object(fields) = &mut projected {
                    fields.remove("jecode_request_state");
                    fields.remove("jecode_cache_prefix");
                    fields.remove(crate::tools::schema::INSPECT);
                    fields.remove(crate::tools::NO_BROWSER);
                    fields.remove(backend::retention::MARKER);
                }
                projected
            })
            .collect();
        let projected = calls::request(projected).map_err(Failure::from)?;
        let request =
            attachments::materialize(projected, pool, self.inputs()).map_err(Failure::from)?;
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
        calls::response(&mut completion.message, &completion.calls);
        if let Err(error) = annotations::store(&mut completion.message, pool) {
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
        self.api.redactor()
    }
    fn set_cancellation(&mut self, cancellation: Cancellation) {
        self.api.cancellation = cancellation;
    }
    fn set_conversation(&mut self, id: Option<String>) {
        self.session_id = id;
    }
    fn services(&self) -> backend::Services {
        backend::Services::from_service(self.api.clone())
    }
    fn prepare_turn(&mut self) -> Result<Option<Limits>, Failure> {
        if self.api.cancellation.requested() {
            return Err(Failure::from("Operation cancelled"));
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
    #[cfg(test)]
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

fn api_error(value: &Value) -> Option<&str> {
    value.get("error").and_then(|error| {
        error
            .as_str()
            .or_else(|| error.get("message").and_then(Value::as_str))
    })
}

fn reasoning_request(effort: Effort) -> Option<Value> {
    (effort != Effort::Default).then(|| Value::object([("effort", Value::string(effort.name()))]))
}

#[cfg(test)]
mod tests;
