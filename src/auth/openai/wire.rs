use crate::auth::oauth::identity_rejection;
use crate::backend::Failure;
use crate::cancel::Cancellation;
use crate::json::{self, Value};
use std::time::Duration;

pub(super) const AUTHORITY: &str = "https://auth.openai.com";
pub(super) const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
pub(super) const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
pub(super) const DISCOVERY: &str = "https://auth.openai.com/.well-known/openid-configuration";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";
pub(super) const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

pub(super) use crate::auth::oauth::{
    base64url, decode_base64url as decode64, form, query_map as query,
};

fn request(url: &str, body: Option<&str>, cancel: &Cancellation) -> Result<Value, Failure> {
    if !url.starts_with("https://auth.openai.com/") {
        return Err("Unexpected OpenAI identity endpoint".into());
    }
    #[cfg(test)]
    let fixture = TEST_ORIGIN
        .lock()
        .map_err(|_| "Token fixture lock failed")?
        .clone();
    #[cfg(test)]
    let endpoint = fixture.as_ref().map_or_else(
        || url.to_string(),
        |origin| url.replacen(AUTHORITY, origin, 1),
    );
    #[cfg(not(test))]
    let endpoint = url.to_string();
    let mut headers = vec![("Accept", "application/json")];
    if body.is_some() {
        headers.push(("Content-Type", "application/x-www-form-urlencoded"));
    }
    let mut decoder = crate::http::Decoder::default();
    let mut response = Vec::new();
    let output = crate::http::run(
        crate::http::Request {
            url: &endpoint,
            method: if body.is_some() { "POST" } else { "GET" },
            headers: &headers,
            body: body.map(str::as_bytes),
            timeout: Some(Duration::from_secs(30)),
            idle: None,
            output_limit: 0,
        },
        cancel,
        &mut |bytes| {
            decoder.feed(bytes, &mut |part| {
                if response.len().saturating_add(part.len()) > 1024 * 1024 {
                    return Err("OpenAI identity response was too large".into());
                }
                response.extend_from_slice(part);
                Ok(())
            })
        },
    )?;
    if output.cancelled || cancel.requested() {
        return Err("Operation cancelled".into());
    }
    if output.timed_out || output.exit_code != Some(0) {
        return Err("Could not complete OpenAI identity request".into());
    }
    let body = String::from_utf8(response).map_err(|_| "OpenAI identity response was not UTF-8")?;
    let status = decoder
        .status
        .ok_or("OpenAI identity response had no status")?;
    if !(200..300).contains(&status) {
        let value = json::parse(&body).ok();
        let code = value
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(|error| {
                error
                    .as_str()
                    .or_else(|| error.get("code").and_then(Value::as_str))
                    .or_else(|| error.get("type").and_then(Value::as_str))
            });
        let safe = code.filter(|code| {
            matches!(
                *code,
                "invalid_grant"
                    | "invalid_client"
                    | "invalid_refresh_token"
                    | "token_expired"
                    | "refresh_token_expired"
                    | "refresh_token_invalidated"
                    | "refresh_token_reused"
            )
        });
        return Err(identity_rejection(
            "OpenAI",
            status,
            code,
            safe,
            decoder.header("retry-after"),
        ));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    json::parse(&body).map_err(|_| "OpenAI identity response was invalid JSON".into())
}

pub(super) fn machine_code(error: &str) -> Option<&str> {
    let code = error.strip_prefix("OpenAI identity request failed: ")?;
    if !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        Some(code)
    } else {
        None
    }
}

#[cfg(test)]
static TEST_ORIGIN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(super) fn set_fixture(origin: Option<String>) {
    *TEST_ORIGIN.lock().unwrap() = origin;
}

pub(super) fn get(url: &str, cancel: &Cancellation) -> Result<Value, String> {
    request(url, None, cancel).map_err(|failure| failure.message)
}
pub(super) fn post(
    url: &str,
    fields: &[(&str, &str)],
    cancel: &Cancellation,
) -> Result<Value, String> {
    request(url, Some(&form(fields)), cancel).map_err(|failure| failure.message)
}

pub(super) fn refresh(fields: &[(&str, &str)], cancel: &Cancellation) -> Result<Value, Failure> {
    request(TOKEN, Some(&form(fields)), cancel)
}

pub(super) fn discovery(cancel: &Cancellation) -> Result<Value, String> {
    let document = get(DISCOVERY, cancel)?;
    if document.get("issuer").and_then(Value::as_str) != Some(AUTHORITY)
        || document
            .get("authorization_endpoint")
            .and_then(Value::as_str)
            != Some(AUTHORIZE)
        || document.get("token_endpoint").and_then(Value::as_str) != Some(TOKEN)
    {
        return Err("Unexpected OpenAI identity discovery document".into());
    }
    Ok(document)
}
