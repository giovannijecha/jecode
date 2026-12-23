pub(crate) mod annotations;
pub(crate) mod attachments;
mod backend;
mod cache;
mod calls;
mod capacity;
mod completion;
mod failure;
mod headers;
mod models;
mod served;
mod stream;
mod transport;

pub use crate::backend::{
    Completion, Failure, FailureKind, Limits, ToolCall, Update, validate_model,
};

use crate::cancel::Cancellation;
use crate::effort::Effort;
use crate::json::Value;
use crate::redact::Redactor;

const BASE_URL: &str = "https://openrouter.ai/api/v1";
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
    if key.is_empty() || key.len() > 512 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("The OpenRouter API key must be a nonempty token without whitespace".into());
    }
    Ok(())
}

impl Api {
    pub fn new(api_key: String) -> Result<Self, String> {
        validate_key(&api_key)?;
        let cancellation = Cancellation::default();
        let account = crate::auth::key_scope(&api_key, &cancellation)?;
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
    pub fn with_key(mut self, key: String) -> Result<Self, String> {
        validate_key(&key)?;
        self.account = crate::auth::key_scope(&key, &self.cancellation)?;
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
                .get_or_init(|| {
                    crate::auth::key_scope("isolated-fixture-key", &Cancellation::default())
                        .unwrap()
                })
                .clone(),
            base_url: endpoint.trim_end_matches("/chat/completions").into(),
            cancellation: Cancellation::default(),
        }
    }
}

impl OpenRouter {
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

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn inputs(&self) -> crate::attachments::Inputs {
        crate::attachments::Inputs {
            image: self.accepts("image"),
            file: self.accepts("file"),
            retained_views: false,
        }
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

    pub fn api(&self) -> Api {
        self.api.clone()
    }

    pub fn effort(&self) -> Effort {
        self.effort
    }

    pub fn set_effort(&mut self, effort: Effort) {
        self.effort = effort;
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

    /// Keep a conversation's prompt cache warm without choosing a provider.
    pub fn set_conversation(&mut self, id: Option<String>) {
        self.session_id = id;
    }

    pub fn redact(&self, text: &str) -> String {
        self.api.redact(text)
    }

    pub fn redactor(&self) -> Redactor {
        self.api.redactor()
    }

    pub fn set_cancellation(&mut self, cancellation: Cancellation) {
        self.api.cancellation = cancellation;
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
            let mut failure = Failure::response(self.redact(&error));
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
