use super::{
    SignInUpdate,
    storage::{self, Record},
};
use crate::auth::{
    landing::Landing,
    oauth::{self, CallbackConfig, IdentityRequest, base64url, form},
    openai::{self, native},
};
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::provider::Failure;

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZE: &str = "https://claude.ai/oauth/authorize";
const TOKEN: &str = "https://platform.claude.com/v1/oauth/token";
const PROFILE: &str = "https://api.anthropic.com/api/oauth/profile";
const SCOPES: &str = "user:profile user:inference";

const CALLBACK: CallbackConfig<'static> = CallbackConfig {
    provider: "Claude",
    host: "localhost",
    path_prefix: "/callback?",
    wrong_path_status: "400 Bad Request",
    include_error_detail: false,
    max_code_len: Some(4096),
};

pub(super) fn sign_in(
    cancel: &Cancellation,
    emit: &mut dyn FnMut(SignInUpdate) -> Result<(), String>,
) -> Result<(Record, Landing), String> {
    let (listener, port) = oauth::bind_callback("Claude")?;
    let redirect = format!("http://localhost:{port}/callback");
    let state = base64url(&native::random(32, cancel)?);
    let verifier = base64url(&native::random(32, cancel)?);
    let challenge = base64url(&native::sha256(verifier.as_bytes(), cancel)?);
    let query = form(&[
        ("code", "true"),
        ("client_id", CLIENT_ID),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("scope", SCOPES),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
    ]);
    let url = format!("{AUTHORIZE}?{query}");
    emit(SignInUpdate::Browser(url.clone()))?;
    let _ = openai::open_browser(&url);
    emit(SignInUpdate::Waiting)?;
    let (values, landing) = oauth::await_callback(&listener, &CALLBACK, &state, cancel)?;
    let code = values
        .get("code")
        .ok_or("Missing Claude authorization code")?;
    let body = Value::object([
        ("grant_type", Value::string("authorization_code")),
        ("client_id", Value::string(CLIENT_ID)),
        ("code", Value::string(code)),
        ("state", Value::string(&state)),
        ("redirect_uri", Value::string(&redirect)),
        ("code_verifier", Value::string(&verifier)),
    ]);
    let value = request(TOKEN, Some(&body), None, cancel).map_err(|failure| failure.message)?;
    let mut record = token_record(&value, None)?;
    let (id, label) = profile(&record.access_token, cancel)?;
    record.id = id;
    record.label = label;
    Ok((record, landing))
}

pub(super) fn refresh(
    record: &Record,
    cancel: &Cancellation,
    #[cfg(test)] endpoint: Option<&str>,
) -> Result<Record, Failure> {
    if record.refresh_token.is_empty() {
        return Err("Claude account has no refresh token; sign in again".into());
    }
    let body = Value::object([
        ("grant_type", Value::string("refresh_token")),
        ("client_id", Value::string(CLIENT_ID)),
        ("refresh_token", Value::string(&record.refresh_token)),
    ]);
    let endpoint_url = TOKEN;
    #[cfg(test)]
    let endpoint_url = endpoint.unwrap_or(endpoint_url);
    let value = request(endpoint_url, Some(&body), None, cancel)?;
    token_record(&value, Some(record)).map_err(Failure::from)
}

pub(super) fn invalid_grant(error: &str) -> bool {
    error == "Claude identity request failed: invalid_grant"
        || error == "Claude identity request failed: invalid_refresh_token"
}

fn token_record(value: &Value, previous: Option<&Record>) -> Result<Record, String> {
    let access_token = required(value, "access_token")?.to_owned();
    if access_token.is_empty() {
        return Err("Claude returned an empty access token".into());
    }
    if value
        .get("token_type")
        .and_then(Value::as_str)
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("Bearer"))
    {
        return Err("Claude returned an unsupported token type".into());
    }
    let refresh_token = match value.get("refresh_token") {
        Some(Value::String(token)) if !token.is_empty() => token.clone(),
        Some(_) => return Err("Claude returned an empty refresh token".into()),
        None => previous
            .map(|record| record.refresh_token.clone())
            .ok_or("Claude sign-in returned no refresh token")?,
    };
    let scopes = value
        .get("scope")
        .and_then(Value::as_str)
        .or_else(|| value.get("scopes").and_then(Value::as_str))
        .map(str::to_owned)
        .or_else(|| previous.map(|record| record.scopes.clone()))
        .unwrap_or_else(|| SCOPES.into());
    if !scopes
        .split_whitespace()
        .any(|scope| scope == "user:inference")
    {
        return Err("Claude did not grant inference access".into());
    }
    let expires_in = match value.get("expires_in") {
        Some(Value::Number(number)) => number
            .parse::<u64>()
            .map_err(|_| "Claude returned an invalid token lifetime")?,
        _ => return Err("Claude returned no token lifetime".into()),
    };
    if expires_in == 0 {
        return Err("Claude returned an expired token".into());
    }
    Ok(Record {
        id: previous.map_or(String::new(), |record| record.id.clone()),
        label: previous.map_or(String::new(), |record| record.label.clone()),
        access_token,
        refresh_token,
        expires_at: storage::now()?.saturating_add(expires_in),
        scopes,
    })
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Claude response omitted {key}"))
}

fn profile(access_token: &str, cancel: &Cancellation) -> Result<(String, String), String> {
    let value =
        request(PROFILE, None, Some(access_token), cancel).map_err(|failure| failure.message)?;
    let account = value
        .get("account")
        .ok_or("Claude profile omitted account")?;
    let id = account
        .get("uuid")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or("Claude profile omitted account identity")?;
    let label = account
        .get("email")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty() && label.len() <= 1024)
        .or_else(|| account.get("display_name").and_then(Value::as_str))
        .unwrap_or("Claude account");
    Ok((id.to_owned(), label.to_owned()))
}

fn request(
    url: &str,
    body: Option<&Value>,
    token: Option<&str>,
    cancel: &Cancellation,
) -> Result<Value, Failure> {
    let expected = url == TOKEN || url == PROFILE;
    #[cfg(test)]
    let expected = expected || url.starts_with("http://127.0.0.1:");
    if !expected {
        return Err("Unexpected Claude identity endpoint".into());
    }
    let bearer = token.map(|token| format!("Bearer {token}"));
    let mut headers = vec![("Accept", "application/json"), ("User-Agent", "jecode/0.1")];
    if body.is_some() {
        headers.push(("Content-Type", "application/json"));
    }
    if let Some(ref bearer) = bearer {
        headers.push(("Authorization", bearer));
        headers.push(("anthropic-version", "2023-06-01"));
        headers.push(("anthropic-beta", "oauth-2025-04-20"));
    }
    let encoded = body.map(Value::encode);
    oauth::identity_request(
        IdentityRequest {
            provider: "Claude",
            url,
            headers: &headers,
            body: encoded.as_deref().map(str::as_bytes),
            code_fields: ["type", "code"],
            safe_codes: &["invalid_grant", "invalid_refresh_token"],
            allow_empty: false,
        },
        cancel,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpStream;

    #[test]
    fn callback_checks_state_and_single_code() {
        let (listener, port) = oauth::bind_callback("Claude").unwrap();
        let send = |target: &str| {
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
            client.write_all(req.as_bytes()).unwrap();
            client
        };
        let _bad_state = send("/callback?code=abc&state=wrong");
        let _dup = send("/callback?code=a&code=b&state=expected");
        let _good = send("/callback?code=a%2Bb&state=expected");
        let (values, _landing) =
            oauth::await_callback(&listener, &CALLBACK, "expected", &Cancellation::default())
                .unwrap();
        assert_eq!(values.get("code").map(String::as_str), Some("a+b"));
        let _declined = send("/callback?error=denied&state=expected");
        let err = oauth::await_callback(&listener, &CALLBACK, "expected", &Cancellation::default())
            .err()
            .unwrap();
        assert_eq!(err, "Claude authorization was declined");
    }

    #[test]
    fn token_response_rejects_missing_inference_and_expiry() {
        let base = Value::object([
            ("access_token", Value::string("access")),
            ("refresh_token", Value::string("refresh")),
            ("expires_in", Value::number(3600)),
            ("scope", Value::string("user:profile")),
        ]);
        assert!(token_record(&base, None).is_err());
        let value = Value::object([
            ("access_token", Value::string("access")),
            ("refresh_token", Value::string("refresh")),
            ("expires_in", Value::number(0)),
            ("scope", Value::string(SCOPES)),
        ]);
        assert!(token_record(&value, None).is_err());
    }

    #[test]
    fn refresh_response_replaces_rotated_token_and_keeps_identity() {
        let previous = Record {
            id: "account-uuid".into(),
            label: "person@example.test".into(),
            access_token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            expires_at: 1,
            scopes: SCOPES.into(),
        };
        let response = Value::object([
            ("access_token", Value::string("new-access")),
            ("refresh_token", Value::string("new-refresh")),
            ("expires_in", Value::number(3600)),
        ]);
        let updated = token_record(&response, Some(&previous)).unwrap();
        assert_eq!(updated.id, previous.id);
        assert_eq!(updated.refresh_token, "new-refresh");
        assert_eq!(updated.access_token, "new-access");
        assert!(updated.expires_at > storage::now().unwrap());
    }
}
