//! Shared streaming HTTP response header/body decoder for backend transports.

use crate::backend::retry::retry_delay;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;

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
}
