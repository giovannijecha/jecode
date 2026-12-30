//! Native HTTP boundary for account metadata and streamed Messages.

use super::{Api, Credential};
use crate::backend::headers::{HttpRequest, HttpResponse, sanitize_failure};
use crate::backend::{Failure, FailureKind, FailureReason, quota_exhausted};
use crate::json::{self, Value};
use crate::redact::Redactor;

const DIAGNOSTIC_LIMIT: usize = 64 * 1024;
const VERSION: &str = "2023-06-01";
const ACCOUNT_BETA: &str = "oauth-2025-04-20";
const GENERATION_BETA: &str = "claude-code-20250219,oauth-2025-04-20";
const GENERATION_AGENT: &str = "claude-cli/2.1.314";
const ACCOUNT_AGENT: &str = "jecode/0.1";

impl Api {
    #[cfg(test)]
    pub(crate) fn extra_usage_disabled(&self) -> Result<bool, String> {
        let usage = self
            .get("/api/oauth/usage")
            .map_err(|failure| failure.message)?;
        Ok(usage
            .get("extra_usage")
            .and_then(|value| value.get("is_enabled"))
            == Some(&Value::Bool(false)))
    }

    pub(super) fn get(&self, path: &str) -> Result<Value, Failure> {
        let response = self.raw("GET", path, None, &mut |_| Ok(()))?;
        if response.status != 200 {
            return Err(
                format!("Anthropic model catalog returned HTTP {}", response.status).into(),
            );
        }
        json::parse(&response.body).map_err(|error| Failure::from(self.redactor().text(&error)))
    }

    pub(super) fn post_stream(
        &self,
        body: &str,
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<HttpResponse, Failure> {
        let path = match self.credential {
            Credential::Session(_) => "/v1/messages?beta=true",
            Credential::ApiKey { .. } => "/v1/messages",
        };
        self.raw("POST", path, Some(body), observer)
    }

    fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<HttpResponse, Failure> {
        let token = match &self.credential {
            Credential::Session(session) => session.access_token(&self.cancellation)?,
            Credential::ApiKey { key, .. } => key.clone(),
        };
        let url = format!("{}{path}", self.base_url);
        let authorization = format!("Bearer {token}");
        let subscription = matches!(self.credential, Credential::Session(_));
        let agent = if subscription && body.is_some() {
            GENERATION_AGENT
        } else {
            ACCOUNT_AGENT
        };
        let mut headers = vec![
            ("authorization", authorization.as_str()),
            ("anthropic-version", VERSION),
            ("user-agent", agent),
        ];
        if subscription {
            headers.push((
                "anthropic-beta",
                if body.is_some() {
                    GENERATION_BETA
                } else {
                    ACCOUNT_BETA
                },
            ));
        }
        if body.is_some() {
            if subscription {
                headers.push(("x-app", "cli"));
            }
            headers.extend([
                ("content-type", "application/json"),
                ("accept", "text/event-stream"),
            ]);
        } else {
            if !subscription {
                headers.push(("content-type", "application/json"));
            }
            headers.push(("accept", "application/json"));
        }
        crate::backend::headers::send(
            HttpRequest {
                provider: "Anthropic",
                url: &url,
                method,
                headers: &headers,
                body: body.map(str::as_bytes),
                request_id_header: Some("request-id"),
                diagnostic_limit: DIAGNOSTIC_LIMIT,
                collect_body: body.is_none(),
            },
            &self.cancellation,
            &self.redactor(),
            observer,
            |status, text| {
                let parsed = json::parse(text).ok();
                let mut error = failure(parsed.as_ref(), Some(status));
                if parsed.is_none() {
                    error.diagnostic = Some(text.to_owned());
                }
                error
            },
        )
    }
}

pub(super) fn failure(value: Option<&Value>, status: Option<u16>) -> Failure {
    let error = value
        .and_then(|value| value.get("error"))
        .or(value)
        .unwrap_or(&Value::Null);
    let kind = error.get("type").and_then(Value::as_str).unwrap_or("");
    let detail = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Anthropic request failed");
    let context = status == Some(413)
        || matches!(
            kind,
            "model_context_window_exceeded" | "context_length_exceeded"
        )
        || (kind == "invalid_request_error"
            && ["prompt is too long", "context window", "context length"]
                .iter()
                .any(|marker| detail.to_ascii_lowercase().contains(marker)));
    let code = error.get("code").and_then(Value::as_str).unwrap_or("");
    let quota = status == Some(402)
        || [kind, code].into_iter().any(|marker| {
            quota_exhausted(marker) || matches!(marker, "billing_error" | "credit_balance_too_low")
        })
        // Claude can report the monthly spend cap as a rate_limit_error.
        || (kind == "rate_limit_error" && {
            let detail = detail.to_ascii_lowercase();
            ["monthly spending limit", "monthly spend limit", "credit balance is too low"]
                .iter()
                .any(|marker| detail.contains(marker))
        });
    let failure_kind = match (status, kind) {
        _ if quota => FailureKind::Terminal,
        _ if context => FailureKind::Context,
        (Some(408 | 425 | 429 | 500..=599), _)
        | (_, "rate_limit_error" | "overloaded_error" | "api_error" | "server_error") => {
            FailureKind::Temporary
        }
        _ => FailureKind::Terminal,
    };
    Failure {
        kind: failure_kind,
        reason: match (status, kind) {
            (Some(429), _) | (_, "rate_limit_error") if !quota => Some(FailureReason::RateLimited),
            (Some(401 | 403), _) | (_, "authentication_error" | "permission_error") => {
                Some(FailureReason::RejectedKey)
            }
            _ => None,
        },
        message: format!(
            "Anthropic {kind}: {detail}{}",
            status.map_or_else(String::new, |status| format!(" (HTTP {status})"))
        ),
        diagnostic: None,
        retry_after: None,
        charges: None,
    }
}

pub(super) fn sanitize(failure: &mut Failure, redactor: &Redactor) {
    sanitize_failure(failure, redactor);
}
