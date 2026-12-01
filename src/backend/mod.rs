//! Model inference and account services independent of a provider's wire format.

pub(crate) mod anthropic;
mod charges;
#[cfg(test)]
mod delegation_tests;
mod failure;
pub(crate) mod openai;
pub(crate) mod openrouter;
mod providers;
pub(crate) mod retention;
mod retry;
pub(crate) mod unconfigured;
mod window;
pub(crate) use charges::{price, quantity};
pub use providers::{available, info};
pub use retention::CacheRetention;
pub use window::{Limits, ModelContext};

use crate::attachments::{Inputs, Pool};
use crate::cancel::Cancellation;
pub use crate::conversation::ToolCall;
use crate::effort::Effort;
use crate::json::Value;
use crate::redact::Redactor;
use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Temporary,
    Empty,
    Context,
    Length,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    RateLimited,
    RejectedKey,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: FailureKind,
    pub reason: Option<FailureReason>,
    pub message: String,
    /// Diagnostic without a consumer-specific next-step hint, when one exists.
    pub diagnostic: Option<String>,
    pub retry_after: Option<Duration>,
    pub charges: Option<Box<Charges>>,
}

pub enum Update {
    /// Request construction is complete and the backend is about to send it.
    Waiting {
        request_bytes: usize,
    },
    Reasoning,
    /// Cumulative provider counters for this request, emitted as soon as available.
    /// Missing fields are unknown; adapters normalize any provider deltas first.
    Usage(Usage),
    /// Newly generated text, appended to the current attempt's response.
    TextDelta(String),
    Working,
    /// How this attempt reaches the provider, for its timing record.
    Transport(&'static str),
}

pub struct Completion {
    /// Canonical assistant message for history; provider extras are stamped by the adapter.
    pub message: Value,
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    pub charges: Option<Charges>,
    /// Local adapter normalization failed after a usable answer arrived.
    pub postprocess_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: Option<usize>,
    pub output_tokens: Option<usize>,
    pub total_tokens: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub cache_write_tokens: Option<usize>,
    pub cache_write_5m_tokens: Option<usize>,
    pub cache_write_1h_tokens: Option<usize>,
    /// Provider-reported reasoning is included in output_tokens, not added to it.
    pub reasoning_tokens: Option<usize>,
}

impl Usage {
    /// Merge snapshots for the same request without summing them.
    /// Component updates make an older total stale.
    pub fn update(&mut self, newer: Self) {
        if newer.total_tokens.is_some() {
            self.total_tokens = newer.total_tokens;
        } else if newer.input_tokens.is_some() || newer.output_tokens.is_some() {
            self.total_tokens = None;
        }
        self.input_tokens = newer.input_tokens.or(self.input_tokens);
        self.output_tokens = newer.output_tokens.or(self.output_tokens);
        self.cached_tokens = newer.cached_tokens.or(self.cached_tokens);
        self.cache_write_tokens = newer.cache_write_tokens.or(self.cache_write_tokens);
        self.cache_write_5m_tokens = newer.cache_write_5m_tokens.or(self.cache_write_5m_tokens);
        self.cache_write_1h_tokens = newer.cache_write_1h_tokens.or(self.cache_write_1h_tokens);
        self.reasoning_tokens = newer.reasoning_tokens.or(self.reasoning_tokens);
    }

    /// Tokens in the active context, using only provider-reported counters.
    pub fn context_tokens(self) -> Option<usize> {
        self.total_tokens.or_else(|| {
            self.input_tokens
                .map(|input| input.saturating_add(self.output_tokens.unwrap_or(0)))
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charges {
    pub providers: Vec<String>,
    pub requests: usize,
    pub priced: usize,
    pub cost: f64,
    pub cached: usize,
    pub cache_written: usize,
    pub byok: bool,
    pub upstream: f64,
}

pub fn validate_model(model: &str) -> Result<(), String> {
    if model.is_empty()
        || model.len() > 256
        || model.chars().any(char::is_whitespace)
        || model.chars().any(char::is_control)
    {
        return Err("The model identifier must be 1-256 characters without whitespace".into());
    }
    Ok(())
}

pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("Backend identifier must use lowercase letters, digits or hyphens".into());
    }
    Ok(())
}

#[derive(Clone)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub prompt_price: Option<f64>,
    pub completion_price: Option<f64>,
    pub efforts: Vec<Effort>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routing {
    Auto,
    Endpoint(String),
    Default,
}

impl Routing {
    pub fn parse(value: &Value) -> Option<Self> {
        match value.get("mode")?.as_str()? {
            "auto" => Some(Self::Auto),
            "default" => Some(Self::Default),
            "endpoint" => value
                .get("endpoint")
                .and_then(Value::as_str)
                .filter(|tag| {
                    !tag.is_empty()
                        && tag.len() <= 128
                        && tag.bytes().all(|byte| byte.is_ascii_graphic())
                })
                .map(|tag| Self::Endpoint(tag.into())),
            _ => None,
        }
    }

    pub fn value(&self) -> Value {
        match self {
            Self::Auto => Value::object([("mode", Value::string("auto"))]),
            Self::Default => Value::object([("mode", Value::string("default"))]),
            Self::Endpoint(tag) => Value::object([
                ("mode", Value::string("endpoint")),
                ("endpoint", Value::string(tag)),
            ]),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Auto => "Auto — Best balance".into(),
            Self::Endpoint(tag) => format!("Endpoint {tag}"),
            Self::Default => "Backend default".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    pub tag: String,
    pub provider: Option<String>,
    pub prompt: Option<f64>,
    pub completion: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub discount: Option<f64>,
    pub context: Option<usize>,
    pub output: Option<usize>,
    pub quantization: Option<String>,
    pub tier: Option<String>,
    pub status: Option<i64>,
    pub uptime: Option<f64>,
    pub latency: Option<f64>,
    pub throughput: Option<f64>,
    pub requests: Option<u64>,
    pub parameters: Option<Vec<String>>,
}

impl Endpoint {
    pub fn supports(&self, parameter: &str) -> Option<bool> {
        self.parameters
            .as_ref()
            .map(|parameters| parameters.iter().any(|value| value == parameter))
    }
}

#[derive(Clone, Debug)]
pub struct Endpoints {
    pub model: String,
    pub list: Vec<Endpoint>,
    pub fetched: Instant,
}

impl Endpoints {
    pub fn find(&self, tag: &str) -> Option<&Endpoint> {
        self.list.iter().find(|endpoint| endpoint.tag == tag)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub routing: Routing,
    pub name: String,
    /// Every fact on one line, for plain output.
    pub description: String,
    /// The measured endpoint's comparable figures, for a table.
    pub metrics: Option<Metrics>,
    /// The facts a table leaves out of its columns.
    pub facts: String,
    pub help: String,
    pub problem: Option<String>,
}

/// Prices per million tokens after discounts, median throughput in tokens
/// per second and median seconds to the first token.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub throughput: Option<f64>,
    pub latency: Option<f64>,
}

/// Every backend accepts the same canonical transcript and tool catalog.
pub trait Backend: Send {
    fn id(&self) -> &'static str;
    fn needs_configuration(&self) -> bool {
        false
    }
    fn has_model(&self) -> bool {
        true
    }
    fn account(&self) -> Option<String> {
        None
    }
    fn model(&self) -> &str;
    fn effort(&self) -> Effort;
    fn set_effort(&mut self, effort: Effort);
    /// Resolve a maintenance preference against the current model's capabilities.
    fn maintenance_effort(&self, requested: Effort) -> Effort {
        requested
    }
    /// Collaborators retain working tools but never receive delegation tools.
    fn set_delegation(&mut self, _enabled: bool) {}
    fn inputs(&self) -> Inputs;
    fn limits(&mut self) -> Result<Option<Limits>, Failure>;
    fn known_limits(&self) -> Option<Limits>;
    /// The provider's standard input window, if we started with a larger one.
    fn context_fallback(&self) -> Option<usize> {
        None
    }
    /// Report usage through `Update::Usage` when the provider supplies it;
    /// `Completion::usage` also supports providers with only a final measurement.
    fn sample(
        &self,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure>;
    /// A per-request effort keeps maintenance independent of the active selection.
    /// Reasoning-neutral backends can retain their ordinary sampling behavior.
    fn sample_with_effort(
        &self,
        _effort: Effort,
        messages: &[Value],
        with_tools: bool,
        output_tokens: Option<usize>,
        pool: Option<&Pool>,
        emit: &mut dyn FnMut(Update) -> Result<(), String>,
    ) -> Result<Completion, Failure> {
        self.sample(messages, with_tools, output_tokens, pool, emit)
    }
    fn redactor(&self) -> Redactor;
    fn set_cancellation(&mut self, cancellation: Cancellation);
    fn set_conversation(&mut self, id: Option<String>);
    fn services(&self) -> Services;
    fn prepare(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Prepares routing and returns the limits for the next inference turn.
    fn prepare_turn(&mut self) -> Result<Option<Limits>, Failure> {
        self.prepare().map_err(Failure::from)?;
        self.limits()
    }
    fn routing(&self) -> Routing {
        Routing::Default
    }
    fn set_routing(&mut self, _routing: Routing) {}
    fn offer_endpoints(&mut self, _endpoints: Endpoints) {}
    fn cached_endpoints(&self) -> Option<Endpoints> {
        None
    }
    fn clone_routing_from(&mut self, _previous: &dyn Backend) {}
    fn as_any(&self) -> &dyn Any;
    #[cfg(test)]
    fn fixture_limits(&mut self, _context: usize, _output: Option<usize>) {}
    #[cfg(test)]
    fn fixture_unknown_limits(&mut self) {}
}

pub struct BackendInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub key_url: Option<&'static str>,
    pub credential_env: &'static [&'static str],
}
/// Checks credential syntax without contacting the backend.
pub fn validate_credential(id: &str, key: &str) -> Result<(), String> {
    Services::for_backend(id, key.to_owned()).map(|_| ())
}

pub trait Service: Send + Sync {
    /// Whether this is a credential-backed service rather than a setup placeholder.
    fn is_configured(&self) -> bool {
        true
    }
    fn id(&self) -> &'static str;
    fn account(&self) -> Option<String> {
        None
    }
    /// Whether catalog effort options describe known model capabilities.
    fn validates_effort(&self) -> bool {
        true
    }
    fn with_credential(&self, key: String) -> Result<Arc<dyn Service>, String>;
    fn with_cancellation(&self, cancellation: Cancellation) -> Arc<dyn Service>;
    fn catalog(&self) -> Result<Vec<Model>, String>;
    fn models(&self, query: &str) -> Result<Vec<Model>, String>;
    fn check_credential(&self) -> Result<(), String>;
    /// Published window metadata from the catalog already loaded for this account.
    fn model_context(&self, _model: &str) -> Option<ModelContext> {
        None
    }
    fn redactor(&self) -> Redactor;
    fn endpoints(&self, _model: &str) -> Result<Option<Endpoints>, String> {
        Ok(None)
    }
    fn routing_entries(
        &self,
        _endpoints: Option<&Endpoints>,
        _current: &Routing,
        _reasoning: bool,
    ) -> Option<Vec<Entry>> {
        None
    }
    fn create(&self, model: String) -> Result<Box<dyn Backend>, String>;
}

#[derive(Clone)]
pub struct Services {
    inner: Arc<dyn Service>,
}

impl Services {
    pub fn is_configured(&self) -> bool {
        self.inner.is_configured()
    }
    pub fn for_backend(id: &str, key: String) -> Result<Self, String> {
        Self::for_credential(&crate::auth::Credential::api_key(id, key))
    }
    pub fn for_credential(credential: &crate::auth::Credential) -> Result<Self, String> {
        match credential.identity.backend.as_str() {
            "openrouter" => Ok(Self::from_service(openrouter::Api::new(
                credential
                    .api_key_material()
                    .ok_or("OpenRouter needs an API key")?
                    .to_owned(),
            )?)),
            "openai-api" => Ok(Self::from_service(openai::Api::with_api_key(
                credential
                    .api_key_material()
                    .ok_or("OpenAI API needs an API key")?
                    .to_owned(),
            )?)),
            "anthropic-api" => Ok(Self::from_service(anthropic::Api::with_api_key(
                credential
                    .api_key_material()
                    .ok_or("Anthropic API needs an API key")?
                    .to_owned(),
            )?)),
            "openai" => Ok(Self::from_service(openai::Api::new(
                credential
                    .openai_session()
                    .ok_or(
                        "OpenAI needs a ChatGPT account; open Settings > Providers > Credentials",
                    )?
                    .clone(),
            )?)),
            "anthropic" => Ok(Self::from_service(anthropic::Api::new(
                credential
                    .anthropic_session()
                    .ok_or(
                        "Anthropic needs a Claude account; open Settings > Providers > Credentials",
                    )?
                    .clone(),
            )?)),
            id => Err(format!("Unknown backend: {id}")),
        }
    }
    pub fn from_service(service: impl Service + 'static) -> Self {
        Self {
            inner: Arc::new(service),
        }
    }
    pub fn id(&self) -> &'static str {
        self.inner.id()
    }
    pub fn account(&self) -> Option<String> {
        self.inner.account()
    }
    pub fn validates_effort(&self) -> bool {
        self.inner.validates_effort()
    }
    pub fn with_credential(&self, key: String) -> Result<Self, String> {
        Ok(Self {
            inner: self.inner.with_credential(key)?,
        })
    }
    pub fn with_cancellation(self, cancellation: Cancellation) -> Self {
        Self {
            inner: self.inner.with_cancellation(cancellation),
        }
    }
    pub fn catalog(&self) -> Result<Vec<Model>, String> {
        self.inner.catalog()
    }
    pub fn models(&self, query: &str) -> Result<Vec<Model>, String> {
        self.inner.models(query)
    }
    pub fn check_credential(&self) -> Result<(), String> {
        self.inner.check_credential()
    }
    pub fn model_context(&self, model: &str) -> Option<ModelContext> {
        self.inner.model_context(model)
    }
    pub fn redact(&self, text: &str) -> String {
        self.redactor().text(text)
    }
    pub fn redactor(&self) -> Redactor {
        self.inner.redactor()
    }
    #[cfg(test)]
    pub fn fixture(endpoint: &str) -> Self {
        Self::from_service(openrouter::Api::fixture(endpoint))
    }
    pub fn endpoints(&self, model: &str) -> Result<Option<Endpoints>, String> {
        self.inner.endpoints(model)
    }
    pub fn routing_entries(
        &self,
        endpoints: Option<&Endpoints>,
        current: &Routing,
        reasoning: bool,
    ) -> Option<Vec<Entry>> {
        self.inner.routing_entries(endpoints, current, reasoning)
    }
    pub fn create(&self, model: String) -> Result<Box<dyn Backend>, String> {
        self.inner.create(model)
    }
}
