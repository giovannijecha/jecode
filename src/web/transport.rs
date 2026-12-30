use super::url::Url;
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::scratch::Area;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub(super) struct Options {
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout_seconds: usize,
    pub max_bytes: Option<usize>,
    pub path_prefix: Option<super::url::PathPrefix>,
}

impl Options {
    pub fn from(arguments: &Value) -> Result<Self, String> {
        let method = match arguments.get("method") {
            None => {
                if arguments.get("body").is_some() {
                    "POST"
                } else {
                    "GET"
                }
            }
            Some(value) => value.as_str().ok_or("method must be an HTTP token")?,
        };
        if !is_token(method) {
            return Err("method must be an HTTP token".into());
        }
        let mut headers = Vec::new();
        if let Some(value) = arguments.get("headers") {
            let Value::Object(entries) = value else {
                return Err("headers must be an object of strings".into());
            };
            for (name, value) in entries {
                let Some(value) = value.as_str() else {
                    return Err("headers must be an object of strings".into());
                };
                if !is_token(name) {
                    return Err("Invalid HTTP header name".into());
                }
                crate::http::validate_header_value(value)?;
                headers.push((name.clone(), value.to_string()));
            }
        }
        let body = arguments
            .get("body")
            .map(|value| value.as_str().ok_or("body must be a string"))
            .transpose()?
            .map(str::to_string);
        let timeout_seconds = integer(arguments, "timeout_seconds", 30, true)?;
        let max_bytes = arguments
            .get("max_bytes")
            .map(|_| integer(arguments, "max_bytes", 0, true))
            .transpose()?;
        let path_prefix = arguments
            .get("path_prefix")
            .map(|value| {
                if matches!(
                    arguments.get("action").and_then(Value::as_str),
                    Some("fetch" | "download")
                ) {
                    return Err("path_prefix is only for crawl".to_string());
                }
                super::url::PathPrefix::parse(
                    value.as_str().ok_or("path_prefix must be a URL path")?,
                )
            })
            .transpose()?;
        Ok(Self {
            path_prefix,
            method: method.to_string(),
            headers,
            body,
            timeout_seconds,
            max_bytes,
        })
    }
}

fn is_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

pub(super) fn integer(
    arguments: &Value,
    key: &str,
    default: usize,
    positive: bool,
) -> Result<usize, String> {
    match arguments.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_usize()
            .filter(|number| !positive || *number > 0)
            .ok_or_else(|| {
                format!(
                    "{key} must be {} integer",
                    if positive {
                        "a positive"
                    } else {
                        "a nonnegative"
                    }
                )
            }),
    }
}

pub(super) struct Response {
    pub final_url: Url,
    pub status: u16,
    pub mime: Option<String>,
    pub bytes: u64,
    pub alias: String,
    pub path: PathBuf,
}

pub(super) struct Failure {
    pub message: String,
    pub progress: Option<Progress>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            progress: None,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

// Bytes count for the interrupted response only; the clock spans all redirects.
pub(super) struct Progress {
    pub phase: &'static str,
    pub elapsed_ms: u128,
    pub bytes_received: u64,
    pub expected_bytes: Option<u64>,
}

fn interrupted(
    reason: &str,
    started: Instant,
    decoder: &crate::http::Decoder,
    bytes_received: u64,
) -> Failure {
    let phase = match (decoder.status, bytes_received) {
        (None, _) => "before_headers",
        (Some(_), 0) => "before_body",
        _ => "body",
    };
    Failure {
        message: format!("HTTP transfer failed: {reason}"),
        progress: Some(Progress {
            phase,
            elapsed_ms: started.elapsed().as_millis(),
            bytes_received,
            expected_bytes: decoder
                .header("content-length")
                .and_then(|length| length.parse().ok()),
        }),
    }
}

/// Headers are always restricted to seed origins. Requests can opt out of
/// that restriction (including plain fetch/download following redirects).
#[derive(Clone, Copy)]
pub(super) struct Origins<'a> {
    pub seeds: &'a [Url],
    pub same_origin: bool,
}

impl Origins<'_> {
    fn includes(&self, url: &Url) -> bool {
        self.seeds.iter().any(|seed| seed.same_origin(url))
    }

    pub fn check(&self, url: &Url, options: &Options) -> Result<(), &'static str> {
        if self.same_origin && !self.includes(url) {
            return Err("URL outside crawl same_origin scope");
        }
        if options
            .path_prefix
            .as_ref()
            .is_some_and(|scope| !scope.allows(url))
        {
            return Err("URL outside crawl path_prefix");
        }
        Ok(())
    }
}

pub(super) fn fetch(
    area: &Area,
    url: &Url,
    options: &Options,
    origins: Origins<'_>,
    prefix: &str,
    cancellation: &Cancellation,
) -> Result<Response, Failure> {
    if cancellation.requested() {
        return Err("Operation cancelled".into());
    }
    let alias = format!("{prefix}/{}.body", unique_id());
    let (_, path) = area.file(&alias, true)?;
    let result = run(&path, url, options, origins, cancellation);
    match result {
        Ok((status, final_url, mime)) => {
            let bytes = fs::metadata(&path)
                .map_err(|error| format!("Could not inspect downloaded file: {error}"))?
                .len();
            if options.max_bytes.is_some_and(|limit| bytes > limit as u64) {
                let _ = fs::remove_file(&path);
                return Err("Response exceeds max_bytes".into());
            }
            Ok(Response {
                final_url,
                status,
                mime,
                bytes,
                alias,
                path,
            })
        }
        Err(error) => {
            let _ = fs::remove_file(&path);
            Err(error)
        }
    }
}

fn run(
    path: &PathBuf,
    url: &Url,
    options: &Options,
    origins: Origins<'_>,
    cancellation: &Cancellation,
) -> Result<(u16, Url, Option<String>), Failure> {
    let started = Instant::now();
    let mut current = url.clone();
    let mut options = options.clone();
    for redirects in 0..=50 {
        origins.check(&current, &options)?;
        let send_headers = origins.includes(&current);
        let (status, final_url, mime, redirect) = run_once(
            path,
            &current,
            &options,
            send_headers,
            started,
            cancellation,
        )?;
        let Some(next) = redirect else {
            return Ok((status, final_url, mime));
        };
        if redirects == 50 {
            return Err("HTTP transfer exceeded 50 redirects".into());
        }
        if (options.method == "POST" && matches!(status, 301 | 302))
            || (status == 303 && options.method != "HEAD")
        {
            options.method = "GET".into();
            options.body = None;
            options.headers.retain(|(name, _)| {
                ![
                    "Content-Length",
                    "Transfer-Encoding",
                    "Content-Type",
                    "Content-Encoding",
                    "Expect",
                ]
                .iter()
                .any(|header| name.eq_ignore_ascii_case(header))
            });
        }
        current = Url::parse(&next)?;
    }
    unreachable!()
}

type Hop = (u16, Url, Option<String>, Option<String>);

fn run_once(
    path: &PathBuf,
    url: &Url,
    options: &Options,
    send_headers: bool,
    started: Instant,
    cancellation: &Cancellation,
) -> Result<Hop, Failure> {
    let mut decoder = crate::http::Decoder::default();
    let mut size = 0u64;
    // One budget spans every redirect, so a later hop gets what is left.
    let timeout =
        Duration::from_secs(options.timeout_seconds as u64).saturating_sub(started.elapsed());
    if timeout.is_zero() {
        return Err(interrupted("timed out", started, &decoder, size));
    }
    let mut file =
        fs::File::create(path).map_err(|error| format!("Could not open download: {error}"))?;
    let headers = if send_headers {
        options
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let output = crate::http::run(
        crate::http::Request {
            url: &url.value,
            method: &options.method,
            headers: &headers,
            body: options.body.as_ref().map(|body| body.as_bytes()),
            timeout: Some(timeout),
            idle: None,
            output_limit: 0,
        },
        cancellation,
        &mut |bytes| {
            decoder.feed(bytes, &mut |part| {
                size = size.saturating_add(part.len() as u64);
                if options.max_bytes.is_some_and(|limit| size > limit as u64) {
                    return Err("Response exceeds max_bytes".into());
                }
                file.write_all(part)
                    .map_err(|error| format!("Could not write download: {error}"))
            })
        },
    )?;
    if output.cancelled {
        return Err("Operation cancelled".into());
    }
    if output.timed_out {
        return Err(interrupted("timed out", started, &decoder, size));
    }
    if output.exit_code != Some(0) {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(interrupted(detail.trim(), started, &decoder, size));
    }
    let status = decoder.status.ok_or("Could not read HTTP status")?;
    let mime = decoder.header("content-type").map(str::to_string);
    let redirect = if matches!(status, 301 | 302 | 303 | 307 | 308) {
        decoder
            .header("location")
            .map(|value| {
                url.resolve(value)
                    .map(|target| target.value)
                    .ok_or("Invalid HTTP redirect location".to_string())
            })
            .transpose()?
    } else {
        None
    };
    Ok((status, url.clone(), mime, redirect))
}

pub(super) fn unique_id() -> String {
    format!(
        "{}-{}-{}",
        now(),
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
