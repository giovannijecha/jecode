use super::{Api, Failure, api_error};
use crate::backend::headers::ResponseHeaders;
use crate::json::Value;
use crate::{json, process};

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;

const DIAGNOSTIC_LIMIT: usize = 256 * 1024;

impl Api {
    pub(super) fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<Value, String> {
        self.send(method, path, body)
            .map_err(|error| self.redact(&error.message))
    }

    pub(super) fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<Value, Failure> {
        let response = self.raw(method, path, body, &mut |_| Ok(()))?;
        let value = json::parse(&response)?;
        if api_error(&value).is_some() {
            return Err(self.failure(&value, 200));
        }
        Ok(value)
    }

    pub(super) fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        observer: &mut impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<String, Failure> {
        // The request, including its token, travels on private child stdin.
        let url = format!("{}{path}", self.base_url);
        let authorization = format!("Bearer {}", self.api_key);
        let mut request_headers = vec![("Authorization", authorization.as_str())];
        if body.is_some() {
            request_headers.extend([("Content-Type", "application/json"), ("Accept", "*/*")]);
        }
        if path == "/chat/completions" {
            request_headers.push(("X-OpenRouter-Metadata", "enabled"));
        }
        let mut decoder = ResponseHeaders::new("OpenRouter", None, DIAGNOSTIC_LIMIT, true);
        let output = crate::http::run(
            crate::http::Request {
                url: &url,
                method,
                headers: &request_headers,
                body: body.map(str::as_bytes),
                timeout: None,
                idle: Some(std::time::Duration::from_secs(120)),
                output_limit: DIAGNOSTIC_LIMIT,
            },
            &self.cancellation,
            &mut |bytes| decoder.feed(bytes, observer),
        )
        .map_err(|error| {
            let mut error = Failure::from(error);
            error.retry_after = decoder.retry_after;
            error
        })?;
        self.response(output, decoder.status, decoder.body, decoder.retry_after)
    }

    fn response(
        &self,
        output: process::Output,
        status: Option<u16>,
        body: Vec<u8>,
        retry_after: Option<std::time::Duration>,
    ) -> Result<String, Failure> {
        if output.cancelled {
            return Err("Operation cancelled".into());
        }
        if output.timed_out {
            return Err(Failure::temporary("OpenRouter connection became inactive"));
        }
        if output.exit_code != Some(0) {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = format!(
                "Could not reach OpenRouter via native HTTP (exit {}): {}",
                output
                    .exit_code
                    .map_or_else(|| "unknown".into(), |code| code.to_string()),
                stderr.trim(),
            );
            return Err(if crate::http::retryable(&output) {
                Failure::temporary(message)
            } else {
                Failure::from(message)
            });
        }
        let status = status.ok_or_else(|| Failure::from("HTTP response had no status"))?;
        let text = if (200..300).contains(&status) {
            String::from_utf8(body)
                .map_err(|_| Failure::from("OpenRouter returned invalid UTF-8"))?
        } else {
            String::from_utf8_lossy(&body).into_owned()
        };
        if !(200..300).contains(&status) {
            let parsed = json::parse(&text).unwrap_or(Value::Null);
            let mut failure = self.failure(&parsed, status);
            failure.retry_after = retry_after;
            return Err(failure);
        }
        Ok(text)
    }
}
