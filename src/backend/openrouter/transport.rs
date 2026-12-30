use super::{Api, Failure, api_error};
use crate::backend::headers::HttpRequest;
use crate::json::{self, Value};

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
        let response = self
            .raw(method, path, body, &mut |_| Ok(()))
            .map_err(|failure| self.sanitize_failure(failure))?;
        let value = json::parse(&response).map_err(|error| Failure::from(self.redact(&error)))?;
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
        crate::backend::headers::send(
            HttpRequest {
                provider: "OpenRouter",
                url: &url,
                method,
                headers: &request_headers,
                body: body.map(str::as_bytes),
                request_id_header: None,
                diagnostic_limit: DIAGNOSTIC_LIMIT,
                collect_body: true,
            },
            &self.cancellation,
            &self.redactor(),
            observer,
            |status, text| {
                let parsed = json::parse(text).unwrap_or(Value::Null);
                self.failure(&parsed, status)
            },
        )
        .map(|response| response.body)
    }
}
