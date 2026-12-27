use super::*;
use crate::test_support::server::{self, Server};
use std::io::{BufRead, BufReader, Write};

type Headers = Vec<(String, Vec<u8>)>;

fn request(reader: &mut impl BufRead) -> (String, Headers, Vec<u8>) {
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut headers = Vec::new();
    loop {
        let mut line = Vec::new();
        assert_ne!(reader.read_until(b'\n', &mut line).unwrap(), 0);
        if line == b"\r\n" {
            break;
        }
        let colon = line.iter().position(|&byte| byte == b':').unwrap();
        let name = std::str::from_utf8(&line[..colon]).unwrap();
        headers.push((
            name.to_ascii_lowercase(),
            line[colon + 1..].trim_ascii().to_vec(),
        ));
    }
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map_or(0, |(_, value)| {
            std::str::from_utf8(value).unwrap().parse().unwrap()
        });
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (first, headers, body)
}

const ASCII_REPLY: &[u8] =
    b"HTTP/1.1 200 OK\r\nX-Fixture: valid\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

fn exchange(headers: &[(&str, &str)], reply: &'static [u8]) -> (String, Headers, Decoder, Vec<u8>) {
    let server = Server::start(move |listener, stop| {
        let mut stream = server::accept(&listener, &stop).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (_, headers, _) = request(&mut BufReader::new(&mut stream));
        stream.write_all(reply).unwrap();
        headers
    });
    let authority = server.endpoint.strip_prefix("http://").unwrap().to_string();
    let mut decoder = Decoder::default();
    let mut body = Vec::new();
    let output = run(
        Request {
            url: &server.endpoint,
            method: "GET",
            headers,
            body: None,
            timeout: Some(Duration::from_secs(5)),
            idle: None,
            output_limit: 0,
        },
        &Cancellation::default(),
        &mut |bytes| {
            decoder.feed(bytes, &mut |part| {
                body.extend_from_slice(part);
                Ok(())
            })
        },
    )
    .unwrap();
    assert_eq!(
        output.exit_code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(decoder.status, Some(200));
    (authority, server.finish(), decoder, body)
}

fn assert_url_authority(headers: &[(&str, &str)]) {
    let (authority, headers, response, body) = exchange(headers, ASCII_REPLY);
    let hosts: Vec<_> = headers
        .iter()
        .filter(|(name, _)| name == "host")
        .map(|(_, value)| value.as_slice())
        .collect();
    assert_eq!(hosts, [authority.as_bytes()]);
    assert!(headers.contains(&("x-fixture".into(), b"valid\ttext".to_vec())));
    assert_eq!(response.header("X-Fixture"), Some("valid"));
    assert_eq!(body, b"ok");
}

#[test]
fn authority_ignores_caller_host() {
    assert_url_authority(&[("hOsT", "127.0.0.1"), ("X-Fixture", "valid\ttext")]);
}

#[test]
fn authority_follows_request_url() {
    assert_url_authority(&[("X-Fixture", "valid\ttext")]);
}

#[test]
fn header_encoding_rejects_non_ascii_before_connecting() {
    let server = Server::start(|listener, stop| server::accept(&listener, &stop).is_err());
    let result = run(
        Request {
            url: &server.endpoint,
            method: "GET",
            headers: &[("X-Fixture", "caf\u{e9}")],
            body: None,
            timeout: Some(Duration::from_secs(5)),
            idle: None,
            output_limit: 4096,
        },
        &Cancellation::default(),
        &mut |_| Ok(()),
    )
    .unwrap();
    assert!(result.exit_code.is_some_and(|code| code != 0));
    assert!(!retryable(&result));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("Native HTTP request header is invalid")
    );
    assert!(server.finish());
}

#[test]
fn header_encoding_receives_latin1_without_changing_the_body() {
    let (_, _, response, body) = exchange(
        &[],
        b"HTTP/1.1 200 OK\r\nX-Fixture: \xa0caf\xe9\xff\xa0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\xff\0",
    );
    assert_eq!(
        response.header("X-Fixture"),
        Some("\u{a0}caf\u{e9}\u{ff}\u{a0}")
    );
    assert_eq!(body, b"\xff\0");
}

#[cfg(target_os = "linux")]
#[test]
fn header_encoding_keeps_utf8_response_fields_next_to_legacy_bytes() {
    let (_, _, response, _) = exchange(
        &[],
        b"HTTP/1.1 200 OK\r\nX-Utf8: caf\xc3\xa9\r\nX-Legacy: \x80\xff\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(response.header("X-Utf8"), Some("caf\u{e9}"));
    assert_eq!(response.header("X-Legacy"), Some("\u{80}\u{ff}"));
}

/// A `web` call chooses the method, so its length must not overrun the request head.
#[test]
fn a_long_method_reaches_the_server_intact() {
    let method = "M".repeat(16 * 1024);
    let server = Server::start(|listener, stop| {
        let stream = server::accept(&listener, &stop).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let (first, _, _) = request(&mut reader);
        writer
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
        first
    });
    let pool = pool::Pool::new();
    let limits = pool::Limits {
        timeout: Some(Duration::from_secs(5)),
        idle: None,
        output: 4096,
    };
    let output = pool
        .run(
            wire_request(&Request {
                url: &server.endpoint,
                method: &method,
                headers: &[],
                body: None,
                timeout: limits.timeout,
                idle: None,
                output_limit: 4096,
            }),
            limits,
            &Cancellation::default(),
            &mut |_| Ok(()),
        )
        .unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(server.finish(), format!("{method} / HTTP/1.1\r\n"));
}

#[test]
fn body_framing_is_owned_by_the_transport_on_reused_connections() {
    let server = Server::start(|listener, stop| {
        let stream = server::accept(&listener, &stop).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut requests = Vec::new();
        for _ in 0..2 {
            requests.push(request(&mut reader));
            writer
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        }
        requests
    });
    // Each caller header disagrees with the body. Neither may change where
    // that body ends or leave bytes at the start of the following request.
    let pool = pool::Pool::new();
    for headers in [
        vec![("cOnTeNt-LeNgTh", "0")],
        vec![("Transfer-Encoding", "chunked"), ("Content-Length", "999")],
    ] {
        let output = pool
            .run(
                wire_request(&Request {
                    url: &server.endpoint,
                    method: "POST",
                    headers: &headers,
                    body: Some(b"payload"),
                    timeout: Some(Duration::from_secs(5)),
                    idle: None,
                    output_limit: 4096,
                }),
                pool::Limits {
                    timeout: Some(Duration::from_secs(5)),
                    idle: None,
                    output: 4096,
                },
                &Cancellation::default(),
                &mut |_| Ok(()),
            )
            .unwrap();
        assert_eq!(
            output.exit_code,
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    for (first, headers, body) in server.finish() {
        assert_eq!(first, "POST / HTTP/1.1\r\n");
        assert_eq!(body, b"payload");
        assert_eq!(
            headers
                .iter()
                .filter(|(name, _)| name == "content-length")
                .count(),
            1
        );
        assert!(!headers.iter().any(|(name, _)| name == "transfer-encoding"));
    }
}
