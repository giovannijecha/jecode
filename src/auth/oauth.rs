//! Shared OAuth encoding, loopback callback handling and identity HTTP requests.

use crate::auth::landing::{self, Landing};
use crate::backend::{Failure, FailureReason, quota_exhausted, retry::retry_delay};
use crate::cancel::Cancellation;
use crate::json::{self, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub(super) struct IdentityRequest<'a> {
    pub provider: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub code_fields: [&'a str; 2],
    pub safe_codes: &'a [&'a str],
    pub allow_empty: bool,
}

pub(super) fn identity_request(
    request: IdentityRequest<'_>,
    cancel: &Cancellation,
) -> Result<Value, Failure> {
    let provider = request.provider;
    let mut decoder = crate::http::Decoder::default();
    let mut bytes = Vec::new();
    let output = crate::http::run(
        crate::http::Request {
            url: request.url,
            method: if request.body.is_some() {
                "POST"
            } else {
                "GET"
            },
            headers: request.headers,
            body: request.body,
            timeout: Some(Duration::from_secs(30)),
            idle: None,
            output_limit: 0,
        },
        cancel,
        &mut |chunk| {
            decoder.feed(chunk, &mut |part| {
                if bytes.len().saturating_add(part.len()) > 1024 * 1024 {
                    return Err(format!("{provider} identity response was too large"));
                }
                bytes.extend_from_slice(part);
                Ok(())
            })
        },
    )?;
    if output.cancelled || cancel.requested() {
        return Err("Operation cancelled".into());
    }
    if output.timed_out || output.exit_code != Some(0) {
        return Err(format!("Could not complete {provider} identity request").into());
    }
    let status = decoder
        .status
        .ok_or_else(|| format!("{provider} identity response had no status"))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{provider} identity response was not UTF-8"))?;
    if !(200..300).contains(&status) {
        let value = json::parse(&text).ok();
        let code = value
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(|error| identity_code(error, request.code_fields));
        let safe = code.filter(|code| request.safe_codes.contains(code));
        return Err(identity_rejection(
            provider,
            status,
            code,
            safe,
            decoder.header("retry-after"),
        ));
    }
    if request.allow_empty && text.trim().is_empty() {
        return Ok(Value::Null);
    }
    json::parse(&text).map_err(|_| format!("{provider} identity response was invalid JSON").into())
}

pub(super) type Callback = (BTreeMap<String, String>, Landing);

pub(super) struct CallbackConfig<'a> {
    pub provider: &'a str,
    pub host: &'a str,
    pub path_prefix: &'a str,
    pub wrong_path_status: &'a str,
    pub include_error_detail: bool,
    pub max_code_len: Option<usize>,
}

pub(super) fn bind_callback(provider: &str) -> Result<(TcpListener, u16), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|_| format!("Could not start {provider} sign-in callback listener"))?;
    listener
        .set_nonblocking(true)
        .map_err(|_| format!("Could not configure {provider} sign-in callback listener"))?;
    let port = listener
        .local_addr()
        .map_err(|_| "Could not read callback address")?
        .port();
    Ok((listener, port))
}

pub(super) fn await_callback(
    listener: &TcpListener,
    config: &CallbackConfig<'_>,
    state: &str,
    cancel: &Cancellation,
) -> Result<Callback, String> {
    let port = listener
        .local_addr()
        .map_err(|_| "Could not read callback address")?
        .port();
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        if cancel.requested() {
            return Err("Operation cancelled".into());
        }
        match listener.accept() {
            Ok((stream, peer)) if peer.ip().is_loopback() => {
                if let Some(callback) = handle_callback(stream, port, config, state, cancel)? {
                    return Ok(callback);
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                cancel.wait(Duration::from_millis(50))?;
            }
            Err(_) => return Err(format!("{} callback listener failed", config.provider)),
        }
    }
    Err(format!("{} sign-in timed out", config.provider))
}

fn handle_callback(
    mut stream: TcpStream,
    port: u16,
    config: &CallbackConfig<'_>,
    state: &str,
    cancel: &Cancellation,
) -> Result<Option<Callback>, String> {
    // Keep the socket non-blocking while reading headers: on Windows Winsock,
    // a short SO_RCVTIMEO timeout leaves a TCP socket in an indeterminate state
    // if more header bytes arrive after the timeout.
    stream
        .set_nonblocking(true)
        .map_err(|_| "Could not configure callback connection")?;
    let prepare_write = |stream: &TcpStream| -> Result<(), String> {
        stream
            .set_nonblocking(false)
            .map_err(|_| "Could not configure callback connection")?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| "Could not configure callback connection".to_owned())
    };
    let mut input = Vec::with_capacity(1024);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !input.windows(4).any(|part| part == b"\r\n\r\n") {
        if cancel.requested() {
            return Err("Operation cancelled".into());
        }
        if Instant::now() >= deadline || input.len() >= 8192 {
            let _ = prepare_write(&stream);
            landing::answer(&mut stream, "400 Bad Request", false);
            return Ok(None);
        }
        let mut chunk = [0u8; 1024];
        match stream.read(&mut chunk) {
            Ok(0) => {
                let _ = prepare_write(&stream);
                landing::answer(&mut stream, "400 Bad Request", false);
                return Ok(None);
            }
            Ok(size) => input.extend_from_slice(&chunk[..size]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                cancel.wait(remaining.min(Duration::from_millis(20)))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                let _ = prepare_write(&stream);
                landing::answer(&mut stream, "400 Bad Request", false);
                return Ok(None);
            }
        }
    }
    prepare_write(&stream)?;
    let Ok(request) = std::str::from_utf8(&input) else {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    };
    let Some((head, _)) = request.split_once("\r\n") else {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    };
    let Some(target) = head
        .strip_prefix("GET ")
        .and_then(|rest| rest.strip_suffix(" HTTP/1.1"))
    else {
        landing::answer(&mut stream, "405 Method Not Allowed", false);
        return Ok(None);
    };
    let Some(query) = target.strip_prefix(config.path_prefix) else {
        landing::answer(&mut stream, config.wrong_path_status, false);
        return Ok(None);
    };
    let host = format!("Host: {}:{port}", config.host);
    if !request
        .split("\r\n")
        .any(|line| line.eq_ignore_ascii_case(&host))
    {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    }
    let Ok(values) = query_map(query) else {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    };
    if values.get("state").map(String::as_str) != Some(state) {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    }
    if let Some(error) = values.get("error") {
        if config.include_error_detail && error.is_empty() {
            landing::answer(&mut stream, "400 Bad Request", false);
            return Ok(None);
        }
        landing::answer(&mut stream, "200 OK", false);
        if config.include_error_detail {
            let safe = if error
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                error.as_str()
            } else {
                "authorization_error"
            };
            return Err(format!(
                "{} authorization was declined: {safe}",
                config.provider
            ));
        }
        return Err(format!("{} authorization was declined", config.provider));
    }
    if values.get("code").is_none_or(|code| {
        code.is_empty() || config.max_code_len.is_some_and(|max| code.len() > max)
    }) {
        landing::answer(&mut stream, "400 Bad Request", false);
        return Ok(None);
    }
    Ok(Some((values, Landing::new(stream))))
}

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
