//! Native HTTPS boundary for OpenAI requests.

use super::{Api, Credential};
use crate::backend::{Failure, FailureKind, FailureReason, quota_exhausted};
use crate::json::{self, Value};
use crate::redact::Redactor;
use std::time::Duration;

const DIAGNOSTIC_LIMIT: usize = 64 * 1024;

pub(super) struct Response {
    pub body: String,
    pub status: u16,
    pub request_id: Option<String>,
    pub retry_after: Option<Duration>,
}

impl Api {
    pub(super) fn get(&self, path: &str) -> Result<Value, Failure> {
        let response = self.raw("GET", path, None, None, &mut |_| Ok(()))?;
        json::parse(&response.body).map_err(|error| Failure::from(self.redactor().text(&error)))
    }

    pub(super) fn post_stream(
        &self,
        path: &str,
        body: &str,
        session: Option<&str>,
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<Response, Failure> {
        self.raw("POST", path, Some(body), session, observer)
    }

    pub(super) fn bearer(&self) -> Result<String, Failure> {
        match &self.credential {
            Credential::Account(session) => session.access_token(&self.cancellation),
            Credential::ApiKey { key, .. } => Ok(key.clone()),
        }
    }

    fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        session: Option<&str>,
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<Response, Failure> {
        let token = self.bearer()?;
        let url = format!("{}{path}", self.base_url);
        let authorization = format!("Bearer {token}");
        let mut headers = vec![("Authorization", authorization.as_str())];
        if body.is_some() {
            headers.extend([
                ("Content-Type", "application/json"),
                ("Accept", "text/event-stream"),
            ]);
        }
        // The ChatGPT route derives prompt cache affinity from this header.
        if let (Credential::Account(_), Some(session)) = (&self.credential, session) {
            headers.push(("session-id", session));
        }
        let mut decoder = crate::backend::headers::ResponseHeaders::new(
            "OpenAI",
            Some("x-request-id"),
            DIAGNOSTIC_LIMIT,
            body.is_none(),
        );
        let mut observer_failed = false;
        let output = crate::http::run(
            crate::http::Request {
                url: &url,
                method,
                headers: &headers,
                body: body.map(str::as_bytes),
                timeout: None,
                idle: Some(Duration::from_secs(120)),
                output_limit: DIAGNOSTIC_LIMIT,
            },
            &self.cancellation,
            &mut |bytes| {
                let result = decoder.feed(bytes, observer);
                if result.is_err() {
                    observer_failed = true;
                }
                result
            },
        )
        .map_err(|error| {
            let message = self.redactor().text(&error);
            let mut failure = if observer_failed || self.cancellation.requested() {
                Failure::from(message)
            } else {
                Failure::temporary(message)
            };
            if let Some(status) = decoder.status {
                failure.message.push_str(&format!("; HTTP {status}"));
            }
            if let Some(id) = &decoder.request_id {
                failure.message.push_str(&format!("; request id: {id}"));
            }
            failure.retry_after = decoder.retry_after;
            failure
        })?;
        if output.cancelled {
            return Err(Failure::from("Operation cancelled"));
        }
        if output.timed_out {
            return Err(Failure::temporary("OpenAI connection became inactive"));
        }
        if output.exit_code != Some(0) {
            let (_, stderr) = self
                .redactor()
                .byte_prefix(&output.stderr, output.stderr_bytes == output.stderr.len());
            let stderr = String::from_utf8_lossy(&stderr);
            let message = format!(
                "Could not reach OpenAI via native HTTP (exit {}): {}",
                output
                    .exit_code
                    .map_or_else(|| "unknown".into(), |code| code.to_string()),
                stderr.trim()
            );
            return Err(if crate::http::retryable(&output) {
                Failure::temporary(message)
            } else {
                Failure::from(message)
            });
        }
        let status = decoder
            .status
            .ok_or_else(|| Failure::temporary("OpenAI returned no HTTP status"))?;
        let body = if (200..300).contains(&status) {
            String::from_utf8(decoder.body)
                .map_err(|_| Failure::from("OpenAI returned invalid UTF-8"))?
        } else {
            // A bounded diagnostic can end inside a UTF-8 sequence.
            String::from_utf8_lossy(&decoder.body).into_owned()
        };
        if !(200..300).contains(&status) {
            let parsed = json::parse(&body).ok();
            let mut error = failure(parsed.as_ref(), Some(status));
            error.retry_after = decoder.retry_after;
            if parsed.is_none() {
                error.diagnostic = Some(body);
            }
            if let Some(id) = decoder.request_id {
                error.message.push_str(&format!("; request id: {id}"));
            }
            sanitize(&mut error, &self.redactor());
            return Err(error);
        }
        Ok(Response {
            body,
            status,
            request_id: decoder.request_id,
            retry_after: decoder.retry_after,
        })
    }
}

pub(super) fn failure(value: Option<&Value>, status: Option<u16>) -> Failure {
    let error = value
        .and_then(|value| value.get("error"))
        .or(value)
        .unwrap_or(&Value::Null);
    let code = error.get("code").and_then(Value::as_str).unwrap_or("");
    let kind = error.get("type").and_then(Value::as_str).unwrap_or("");
    let markers = [code, kind];
    let param = error.get("param").and_then(Value::as_str).unwrap_or("");
    let detail = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .and_then(|value| value.get("detail"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            value
                .and_then(|value| value.get("message"))
                .and_then(Value::as_str)
        })
        .unwrap_or("Request failed");
    let mut message = format!(
        "OpenAI {}: {detail}",
        status.map_or_else(
            || "response failed".into(),
            |status| format!("HTTP {status}")
        )
    );
    if !code.is_empty() {
        message.push_str(&format!("; code: {code}"));
    }
    if !param.is_empty() {
        message.push_str(&format!("; param: {param}"));
    }
    if markers.contains(&"subscription_sharing_usage_limit_exceeded") {
        message.push_str(". Manage usage at https://chatgpt.com/settings/usage");
    }
    let quota = status == Some(402) || markers.into_iter().any(quota_exhausted);
    let rate_limited = !quota
        && (status == Some(429)
            || markers
                .into_iter()
                .any(|marker| matches!(marker, "rate_limit_exceeded" | "slow_down")));
    let temporary = rate_limited
        || matches!(status, Some(408 | 425 | 500..=599))
        || markers.into_iter().any(|marker| {
            matches!(
                marker,
                "server_error"
                    | "server_is_overloaded"
                    | "subscription_sharing_usage_unavailable"
                    | "subscription_sharing_user_unavailable"
            )
        });
    Failure {
        kind: if quota {
            FailureKind::Terminal
        } else if temporary {
            FailureKind::Temporary
        } else if code == "context_length_exceeded" {
            FailureKind::Context
        } else if code == "max_output_tokens" {
            FailureKind::Length
        } else {
            FailureKind::Terminal
        },
        reason: rate_limited.then_some(FailureReason::RateLimited),
        message,
        diagnostic: value.map(Value::encode),
        retry_after: None,
        charges: None,
    }
}

pub(super) fn sanitize(failure: &mut Failure, redactor: &Redactor) {
    fn field(value: &mut String, redactor: &Redactor) {
        *value = redactor.text(value);
        if value.len() > 8192 {
            let end = value.floor_char_boundary(8192);
            value.truncate(end);
            value.push_str(" [diagnostic truncated]");
        }
    }
    field(&mut failure.message, redactor);
    if let Some(diagnostic) = &mut failure.diagnostic {
        field(diagnostic, redactor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_body_is_observed_without_retaining_a_second_copy() {
        let mut headers = crate::backend::headers::ResponseHeaders::new(
            "OpenAI",
            Some("x-request-id"),
            DIAGNOSTIC_LIMIT,
            false,
        );
        let mut observed = Vec::new();
        let body = vec![b'x'; 128 * 1024];
        headers
            .feed(b"HTTP/1.1 200 OK\r\n\r\n", &mut |_| Ok(()))
            .unwrap();
        headers
            .feed(&body, &mut |bytes| {
                observed.extend_from_slice(bytes);
                Ok(())
            })
            .unwrap();
        assert_eq!(observed, body);
        assert!(headers.body.is_empty());
    }

    #[test]
    fn error_bodies_are_bounded_and_never_delivered_to_the_stream() {
        let mut headers = crate::backend::headers::ResponseHeaders::new(
            "OpenAI",
            Some("x-request-id"),
            DIAGNOSTIC_LIMIT,
            false,
        );
        headers
            .feed(b"HTTP/1.1 503 Unavailable\r\n\r\n", &mut |_| {
                panic!("HTTP error reached stream")
            })
            .unwrap();
        headers
            .feed(&vec![b'x'; 128 * 1024], &mut |_| {
                panic!("HTTP error reached stream")
            })
            .unwrap();
        assert_eq!(headers.body.len(), 64 * 1024);
    }

    #[test]
    fn http_decoder_handles_split_headers_and_delivers_only_body() {
        let mut decoder = crate::backend::headers::ResponseHeaders::new(
            "OpenAI",
            Some("x-request-id"),
            DIAGNOSTIC_LIMIT,
            false,
        );
        let mut seen = Vec::new();
        for chunk in b"HTTP/1.1 200 OK\r\nx-request-id: req_1\r\n\r\ndata: hi\n\n".chunks(5) {
            decoder
                .feed(chunk, &mut |body| {
                    seen.extend_from_slice(body);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(seen, b"data: hi\n\n");
        assert_eq!(decoder.request_id.as_deref(), Some("req_1"));
    }

    #[test]
    fn structured_error_preserves_code_and_parameter_without_retrying_plan_limit() {
        let value = json::parse(r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","param":"model","message":"limit"}}"#).unwrap();
        let failure = failure(Some(&value), Some(429));
        assert_eq!(failure.kind, FailureKind::Terminal);
        assert!(failure.message.contains("HTTP 429"));
        assert!(failure.message.contains("param: model"));
        assert!(failure.message.contains("settings/usage"));
        assert!(failure.diagnostic.as_deref().unwrap().contains("\"error\""));
    }

    #[test]
    fn ordinary_rate_limit_is_temporary_without_plan_usage_hint() {
        let value =
            json::parse(r#"{"error":{"code":"rate_limit_exceeded","message":"slow down"}}"#)
                .unwrap();
        let failure = failure(Some(&value), Some(429));
        assert_eq!(failure.kind, FailureKind::Temporary);
        assert_eq!(failure.reason, Some(FailureReason::RateLimited));
        assert!(!failure.message.contains("settings/usage"));
    }

    #[test]
    fn transient_stream_codes_do_not_need_an_http_error_status() {
        for code in ["slow_down", "server_is_overloaded"] {
            let value = Value::object([("error", Value::object([("code", Value::string(code))]))]);
            let failure = failure(Some(&value), None);
            assert_eq!(failure.kind, FailureKind::Temporary);
            assert_eq!(
                failure.reason,
                (code == "slow_down").then_some(FailureReason::RateLimited)
            );
        }
    }

    #[test]
    fn diagnostic_is_redacted_before_it_is_bounded() {
        let secret = "secret-token-123";
        let mut failure = failure(
            Some(
                &json::parse(&format!(r#"{{"detail":"{}{}"}}"#, "x".repeat(8180), secret)).unwrap(),
            ),
            Some(403),
        );
        sanitize(&mut failure, &Redactor::new(secret.into()));
        assert!(!failure.message.contains(secret));
        assert!(!failure.diagnostic.as_deref().unwrap().contains(secret));
        assert!(
            failure
                .diagnostic
                .as_deref()
                .unwrap()
                .contains("[diagnostic truncated]")
        );
    }
}
