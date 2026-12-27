use super::{Failure, FailureKind as Kind};
use crate::backend::{FailureReason, quota_exhausted};
use crate::json::Value;

const KEY_HINT: &str = " Check your key with jecode setup.";

impl Failure {
    pub fn response(message: impl Into<String>) -> Self {
        let message = message.into();
        if message.contains("stream ended before [DONE]") {
            Self::temporary(message)
        } else if message == "OpenRouter returned neither text nor executable tool calls" {
            Self {
                kind: Kind::Empty,
                reason: None,
                message,
                diagnostic: None,
                retry_after: None,
                charges: None,
            }
        } else if message.contains("finish_reason: length") {
            Self {
                kind: Kind::Length,
                reason: None,
                message,
                diagnostic: None,
                retry_after: None,
                charges: None,
            }
        } else {
            Self::from(message)
        }
    }
    pub fn api(value: &Value, status: u16) -> Self {
        let (detail, provider_marker) = provider_detail(value);
        let error = value.get("error");
        let code = error.and_then(|error| error.get("code"));
        let status = code
            .and_then(Value::as_usize)
            .and_then(|code| u16::try_from(code).ok())
            .or_else(|| {
                code.and_then(Value::as_str)
                    .and_then(|code| code.parse().ok())
            })
            .unwrap_or(status);
        let marker = code
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = detail.to_ascii_lowercase();
        let kind = field(error, "type").unwrap_or("").to_ascii_lowercase();
        let markers = [marker.as_str(), provider_marker.as_str(), kind.as_str()];
        let quota = status == 402 || markers.into_iter().any(quota_exhausted);
        let context = markers.iter().any(|marker| {
            matches!(
                *marker,
                "context_length_exceeded" | "context_window_exceeded"
            )
        }) || ((status == 400 || status == 413 || status == 422)
            && (text.contains("context length")
                || text.contains("context window")
                || text.contains("maximum context")
                || text.contains("too many tokens")));
        let temporary = matches!(status, 408 | 425 | 429 | 500..=599)
            || markers.iter().any(|marker| {
                matches!(
                    *marker,
                    "server_error"
                        | "rate_limit_exceeded"
                        | "overloaded_error"
                        | "timeout"
                        | "provider_error"
                )
            });
        let detail = if detail.trim().is_empty() {
            "Request failed"
        } else {
            detail.trim_end()
        };
        let mut message = format!("OpenRouter HTTP {status}: {detail}");
        if !matches!(message.chars().last(), Some('.' | '!' | '?')) {
            message.push('.');
        }
        let diagnostic = if status == 401 {
            let diagnostic = message.clone();
            message.push_str(KEY_HINT);
            Some(diagnostic)
        } else {
            None
        };
        if status == 404
            && text.contains("no endpoints found")
            && text.contains("filter by image support")
        {
            message.push_str(
                " Use /model to choose an image-capable model or remove the image attachment.",
            );
        } else if status == 413 && text.contains("request body exceeds") {
            message.push_str(" Reduce attachments or conversation size and retry.");
        }
        Self {
            kind: if quota {
                Kind::Terminal
            } else if context {
                Kind::Context
            } else if temporary && text.contains("empty response") {
                Kind::Empty
            } else if temporary {
                Kind::Temporary
            } else {
                Kind::Terminal
            },
            reason: if status == 401 {
                Some(FailureReason::RejectedKey)
            } else if !quota && (status == 429 || markers.contains(&"rate_limit_exceeded")) {
                Some(FailureReason::RateLimited)
            } else {
                None
            },
            message,
            diagnostic,
            retry_after: None,
            charges: None,
        }
    }
}

impl super::Api {
    pub(super) fn failure(&self, value: &Value, status: u16) -> Failure {
        let mut failure = Failure::api(value, status);
        failure.charges = super::served::Report::from_response(value).failure_charges();
        self.sanitize_failure(failure)
    }

    pub(super) fn sanitize_failure(&self, mut failure: Failure) -> Failure {
        // Redact before clipping: otherwise a clipped key could retain a secret prefix.
        self.sanitize_message(&mut failure.message);
        if let Some(diagnostic) = &mut failure.diagnostic {
            self.sanitize_message(diagnostic);
        }
        failure
    }

    fn sanitize_message(&self, message: &mut String) {
        *message = self.redact(message);
        if message.len() > 8192 {
            let end = message.floor_char_boundary(8192);
            message.truncate(end);
            message.push_str(" [provider diagnostic truncated]");
        }
    }
}

fn provider_detail(value: &Value) -> (String, String) {
    let mut detail = super::api_error(value)
        .unwrap_or("Request failed")
        .to_owned();
    let metadata = value.get("error").and_then(|error| error.get("metadata"));
    let raw = metadata.and_then(|value| value.get("raw"));
    let parsed = raw
        .and_then(Value::as_str)
        .and_then(|text| crate::json::parse(text).ok());
    let underlying = parsed
        .as_ref()
        .or(raw)
        .map(|value| value.get("error").unwrap_or(value));
    // A generic wrapper code must not hide an explicit upstream quota failure.
    let provider_marker = [
        field(metadata, "provider_error_code"),
        field(underlying, "code"),
        field(underlying, "type"),
    ]
    .into_iter()
    .flatten()
    .map(str::to_ascii_lowercase)
    .min_by_key(|code| !quota_exhausted(code))
    .unwrap_or_default();
    for (name, text) in [
        ("provider", field(metadata, "provider_name")),
        (
            "code",
            (!provider_marker.is_empty()).then_some(provider_marker.as_str()),
        ),
        ("parameter", field(underlying, "param")),
        ("detail", field(underlying, "message")),
    ] {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            detail.push_str(&format!("; {name}: {text}"));
        }
    }
    if parsed.is_none()
        && let Some(text) = raw
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    {
        detail.push_str(&format!("; detail: {text}"));
    }
    (detail, provider_marker)
}

fn field<'a>(value: Option<&'a Value>, name: &str) -> Option<&'a str> {
    value
        .and_then(|value| value.get(name))
        .and_then(Value::as_str)
}
#[cfg(test)]
mod tests;
