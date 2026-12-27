//! Shared OAuth encoding and identity rejection handling.

use crate::backend::{Failure, FailureReason, quota_exhausted, retry::retry_delay};
use std::collections::BTreeMap;

/// Keep provider field precedence unless a more specific quota marker rules out retry.
pub(super) fn identity_code<'a>(
    error: &'a crate::json::Value,
    fields: [&str; 2],
) -> Option<&'a str> {
    error.as_str().or_else(|| {
        fields
            .into_iter()
            .filter_map(|field| error.get(field)?.as_str())
            .min_by_key(|code| !quota_exhausted(code))
    })
}

pub(super) fn identity_rejection(
    provider: &str,
    status: u16,
    code: Option<&str>,
    safe_code: Option<&str>,
    retry_after: Option<&str>,
) -> Failure {
    // Never echo arbitrary identity error text: it can contain credentials.
    let detail = safe_code.map_or_else(|| format!("HTTP {status}"), str::to_owned);
    let message = format!("{provider} identity request failed: {detail}");
    // A rotating POST must not be replayed after a lost response, gateway
    // failure or unqualified internal error. Only clear rejections can retry.
    let retryable = safe_code.is_none()
        && !code.is_some_and(quota_exhausted)
        && match status {
            425 | 429 => true,
            500 | 503 => {
                matches!(
                    code,
                    Some("temporarily_unavailable" | "service_unavailable" | "overloaded_error")
                ) || (status == 500 && matches!(code, Some("server_error" | "api_error")))
            }
            _ => false,
        };
    let mut failure = if retryable {
        let mut failure = Failure::temporary(message);
        failure.reason = (status == 429).then_some(FailureReason::RateLimited);
        failure
    } else {
        Failure::from(message)
    };
    failure.retry_after = retry_after.and_then(retry_delay);
    failure
}

pub(crate) fn base64url(bytes: &[u8]) -> String {
    crate::base64::encode(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

pub(crate) fn decode_base64url(text: &str) -> Result<Vec<u8>, String> {
    if text.is_empty()
        || text.len() % 4 == 1
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Invalid base64url value".into());
    }
    let mut standard = text.replace('-', "+").replace('_', "/");
    while !standard.len().is_multiple_of(4) {
        standard.push('=');
    }
    let bytes = crate::base64::decode(&standard)?;
    if base64url(&bytes) != text {
        return Err("Noncanonical base64url value".into());
    }
    Ok(bytes)
}

pub(crate) fn encode_component(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

pub(crate) fn decode_component(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| "Invalid callback encoding")?;
                output.push(u8::from_str_radix(hex, 16).map_err(|_| "Invalid callback encoding")?);
                index += 3;
            }
            b'%' => return Err("Invalid callback encoding".into()),
            b'+' => {
                output.push(b' ');
                index += 1;
            }
            byte => {
                output.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(output).map_err(|_| "Invalid callback UTF-8".into())
}

pub(crate) fn query_map(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    if text.is_empty() {
        return Ok(values);
    }
    for pair in text.split('&') {
        let (key, value) = pair.split_once('=').ok_or("Invalid callback parameter")?;
        let key = decode_component(key)?;
        if values.insert(key, decode_component(value)?).is_some() {
            return Err("Duplicate callback parameter".into());
        }
    }
    Ok(values)
}

pub(crate) fn form(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}
