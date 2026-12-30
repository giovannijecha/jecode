//! Shared streaming HTTP runner, response header/body decoder and failure sanitization.

use crate::backend::{Failure, retry::retry_delay};
use crate::cancel::Cancellation;
use crate::redact::Redactor;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const DIAGNOSTIC_CLIP_BYTES: usize = 8192;

pub(crate) struct HttpRequest<'a> {
    pub provider: &'static str,
    pub url: &'a str,
    pub method: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub request_id_header: Option<&'static str>,
    pub diagnostic_limit: usize,
    pub collect_body: bool,
}

#[derive(Debug)]
pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub request_id: Option<String>,
    pub retry_after: Option<Duration>,
}

/// Runs one native HTTP request for a backend adapter, feeding 2xx body chunks
/// to `observer` and classifying non-2xx responses through `classify`.
pub(crate) fn send(
    request: HttpRequest<'_>,
    cancellation: &Cancellation,
    redactor: &Redactor,
    observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    classify: impl FnOnce(u16, &str) -> Failure,
) -> Result<HttpResponse, Failure> {
    let provider = request.provider;
    let mut decoder = ResponseHeaders::new(
        provider,
        request.request_id_header,
        request.diagnostic_limit,
        request.collect_body,
    );
    let mut observer_failed = false;
    let output = crate::http::run(
        crate::http::Request {
            url: request.url,
            method: request.method,
            headers: request.headers,
            body: request.body,
            timeout: None,
            idle: Some(Duration::from_secs(120)),
            output_limit: request.diagnostic_limit,
        },
        cancellation,
        &mut |bytes| {
            let result = decoder.feed(bytes, observer);
            if result.is_err() {
                observer_failed = true;
            }
            result
        },
    )
    .map_err(|error| {
        let mut failure = if observer_failed || cancellation.requested() {
            Failure::from(error)
        } else {
            Failure::temporary(error)
        };
        if let Some(status) = decoder.status {
            failure.message.push_str(&format!("; HTTP {status}"));
        }
        if let Some(id) = &decoder.request_id {
            failure.message.push_str(&format!("; request id: {id}"));
        }
        failure.retry_after = decoder.retry_after;
        sanitize_failure(&mut failure, redactor);
        failure
    })?;
    finish(
        provider,
        output,
        decoder.status,
        decoder.body,
        decoder.request_id,
        decoder.retry_after,
        redactor,
        classify,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    provider: &'static str,
    output: crate::process::Output,
    status: Option<u16>,
    body: Vec<u8>,
    request_id: Option<String>,
    retry_after: Option<Duration>,
    redactor: &Redactor,
    classify: impl FnOnce(u16, &str) -> Failure,
) -> Result<HttpResponse, Failure> {
    if output.cancelled {
        return Err(Failure::from("Operation cancelled"));
    }
    if output.timed_out {
        return Err(Failure::temporary(format!(
            "{provider} connection became inactive"
        )));
    }
    if output.exit_code != Some(0) {
        let (_, stderr) =
            redactor.byte_prefix(&output.stderr, output.stderr_bytes == output.stderr.len());
        let message = format!(
            "Could not reach {provider} via native HTTP (exit {}): {}",
            output
                .exit_code
                .map_or_else(|| "unknown".into(), |code| code.to_string()),
            String::from_utf8_lossy(&stderr).trim()
        );
        return Err(if crate::http::retryable(&output) {
            Failure::temporary(message)
        } else {
            Failure::from(message)
        });
    }
    let status =
        status.ok_or_else(|| Failure::temporary(format!("{provider} returned no HTTP status")))?;
    let body = if (200..300).contains(&status) {
        String::from_utf8(body)
            .map_err(|_| Failure::from(format!("{provider} returned invalid UTF-8")))?
    } else {
        // A bounded diagnostic can end inside a UTF-8 sequence.
        String::from_utf8_lossy(&body).into_owned()
    };
    if !(200..300).contains(&status) {
        let mut error = classify(status, &body);
        error.retry_after = error.retry_after.or(retry_after);
        if let Some(id) = &request_id {
            error.message.push_str(&format!("; request id: {id}"));
        }
        sanitize_failure(&mut error, redactor);
        return Err(error);
    }
    Ok(HttpResponse {
        status,
        body,
        request_id,
        retry_after,
    })
}

/// Redacts before clipping so a clipped token cannot leave a secret prefix behind.
pub(crate) fn sanitize_failure(failure: &mut Failure, redactor: &Redactor) {
    fn field(value: &mut String, redactor: &Redactor) {
        *value = redactor.text(value);
        if value.len() > DIAGNOSTIC_CLIP_BYTES {
            let end = value.floor_char_boundary(DIAGNOSTIC_CLIP_BYTES);
            value.truncate(end);
            value.push_str(" [diagnostic truncated]");
        }
    }
    field(&mut failure.message, redactor);
    if let Some(diagnostic) = &mut failure.diagnostic {
        field(diagnostic, redactor);
    }
}

pub(crate) struct ResponseHeaders {
    provider: &'static str,
    request_id_header: Option<&'static str>,
    diagnostic_limit: usize,
    pending: Vec<u8>,
    pub body: Vec<u8>,
    pub status: Option<u16>,
    pub request_id: Option<String>,
    pub retry_after: Option<Duration>,
    ready: bool,
    pub collect_body: bool,
}

impl ResponseHeaders {
    pub fn new(
        provider: &'static str,
        request_id_header: Option<&'static str>,
        diagnostic_limit: usize,
        collect_body: bool,
    ) -> Self {
        Self {
            provider,
            request_id_header,
            diagnostic_limit,
            pending: Vec::new(),
            body: Vec::new(),
            status: None,
            request_id: None,
            retry_after: None,
            ready: false,
            collect_body,
        }
    }

    pub fn feed(
        &mut self,
        bytes: &[u8],
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.ready {
            return self.body(bytes, observer);
        }
        self.pending.extend_from_slice(bytes);
        loop {
            let header_bytes = &self.pending[..self.pending.len().min(MAX_HEADER_BYTES)];
            let Some(end) = header_bytes
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            else {
                if self.pending.len() >= MAX_HEADER_BYTES {
                    return Err(format!("{} HTTP headers are too large", self.provider));
                }
                return Ok(());
            };
            let header = self.pending.drain(..end + 4).collect::<Vec<_>>();
            let header = std::str::from_utf8(&header)
                .map_err(|_| format!("{} returned invalid HTTP headers", self.provider))?;
            let status = header
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u16>().ok())
                .ok_or_else(|| format!("{} returned invalid HTTP status", self.provider))?;
            self.status = Some(status);
            if let Some(target) = self.request_id_header {
                self.request_id = header.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    (name.eq_ignore_ascii_case(target)
                        && value.trim().bytes().all(|byte| byte.is_ascii_graphic()))
                    .then(|| value.trim().to_owned())
                });
            }
            self.retry_after = header.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("retry-after")
                    .then(|| retry_delay(value.trim()))
                    .flatten()
            });
            if (100..200).contains(&status) {
                continue;
            }
            self.ready = true;
            let rest = std::mem::take(&mut self.pending);
            return self.body(&rest, observer);
        }
    }

    fn body(
        &mut self,
        bytes: &[u8],
        observer: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        if self
            .status
            .is_some_and(|status| (200..300).contains(&status))
        {
            if self.collect_body {
                self.body.extend_from_slice(bytes);
            }
            observer(bytes)
        } else {
            let keep = bytes
                .len()
                .min(self.diagnostic_limit.saturating_sub(self.body.len()));
            self.body.extend_from_slice(&bytes[..keep]);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_limit_is_independent_of_chunk_boundaries_and_body_size() {
        let mut wire = b"HTTP/1.1 200 OK\r\nX-Test: ".to_vec();
        wire.resize(MAX_HEADER_BYTES - 3, b'x');
        wire.extend_from_slice(b"\r\n\r\n");
        for split in [0, MAX_HEADER_BYTES - 1] {
            let mut headers = ResponseHeaders::new("Test", None, 0, false);
            headers.feed(&wire[..split], &mut |_| Ok(())).unwrap();
            assert!(headers.feed(&wire[split..], &mut |_| Ok(())).is_err());
        }
        let mut headers = ResponseHeaders::new("Test", None, 0, true);
        let mut valid = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
        valid.extend(vec![b'x'; MAX_HEADER_BYTES]);
        headers.feed(&valid, &mut |_| Ok(())).unwrap();
        assert_eq!(headers.body.len(), MAX_HEADER_BYTES);
    }

    #[test]
    fn fragmented_headers_and_server_delay_do_not_enter_sse() {
        let wire = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 429 Retry\r\nRetry-After: 90\r\nX-Request-Id: req-1\r\n\r\nbody";
        let mut headers = ResponseHeaders::new("Test", Some("x-request-id"), 1024, true);
        let mut observed = Vec::new();
        for bytes in wire.chunks(3) {
            headers
                .feed(bytes, &mut |chunk| {
                    observed.extend_from_slice(chunk);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(headers.status, Some(429));
        assert_eq!(headers.retry_after, Some(Duration::from_secs(90)));
        assert_eq!(headers.request_id.as_deref(), Some("req-1"));
        assert_eq!(headers.body, b"body");
        assert!(observed.is_empty());
        assert!(retry_delay("Wed, 21 Oct 2015 07:28:00 GMT").is_some());
        assert!(retry_delay("Wed, 31 Feb 2026 07:28:00 GMT").is_none());
    }

    #[test]
    fn missing_status_is_temporary_and_native_stderr_is_redacted() {
        let secret = "sk-isolated-secret-value";
        let redactor = Redactor::new(secret.into());
        let ok_output = crate::process::Output {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: Some(0),
            input_error: None,
            timed_out: false,
            stdout_bytes: 0,
            stderr_bytes: 0,
            stdout_truncated: false,
            cancelled: false,
        };
        let missing = finish(
            "OpenRouter",
            ok_output,
            None,
            Vec::new(),
            None,
            None,
            &redactor,
            |_, _| unreachable!(),
        )
        .unwrap_err();
        assert_eq!(missing.kind, crate::backend::FailureKind::Temporary);
        assert!(missing.message.contains("no HTTP status"));

        let stderr = format!("Native HTTP receive failed for {secret}").into_bytes();
        let failed_output = crate::process::Output {
            stdout: Vec::new(),
            stderr_bytes: stderr.len(),
            stderr,
            exit_code: Some(2),
            input_error: None,
            timed_out: false,
            stdout_bytes: 0,
            stdout_truncated: false,
            cancelled: false,
        };
        let failed = finish(
            "OpenRouter",
            failed_output,
            None,
            Vec::new(),
            None,
            None,
            &redactor,
            |_, _| unreachable!(),
        )
        .unwrap_err();
        assert_eq!(failed.kind, crate::backend::FailureKind::Temporary);
        assert!(!failed.message.contains(secret));
        assert!(failed.message.contains("native HTTP (exit 2)"));
    }
}
