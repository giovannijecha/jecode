use super::*;
use crate::test_support::server::{self, Server};
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;

fn round_trip(body: &str) -> (Vec<String>, Vec<u8>) {
    let server = Server::start(move |listener, stop| {
        let mut stream = server::accept(&listener, &stop)?;
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut headers = Vec::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0, "missing headers");
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().unwrap();
            }
            headers.push(line.trim_end().to_owned());
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let response = b"{\"ok\":true}";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
        stream.write_all(response).unwrap();
        Ok::<_, std::io::Error>((headers, body))
    });

    let api = Api::fixture(&format!("{}/chat/completions", server.endpoint));
    let mut observed = Vec::new();
    let response = api.raw("POST", "/chat/completions", Some(body), &mut |part| {
        observed.extend_from_slice(part);
        Ok(())
    });
    let received = server.finish();
    assert_eq!(response.unwrap(), "{\"ok\":true}");
    let (headers, received) = received.unwrap();
    assert_eq!(observed, b"{\"ok\":true}");
    assert!(
        headers
            .iter()
            .any(|line| line == "Authorization: Bearer isolated-fixture-key")
    );
    assert!(
        headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("Content-Type: application/json"))
    );
    assert!(headers.iter().any(|line| line == "Accept: */*"));
    (headers, received)
}

#[test]
fn large_json_request_preserves_bytes_auth_and_response_stream() {
    // Literal @ must remain data, including at a common buffer boundary.
    let prefix = "x".repeat(256 * 1024 - "{\"text\":\"".len());
    let body = format!(
        "{{\"text\":\"{}{}\\\"\\\\é🦀\"}}",
        prefix,
        "@".repeat(11 * 1024 * 1024)
    );
    let (_, received) = round_trip(&body);
    assert_eq!(received, body.as_bytes());
}

#[test]
fn large_multimodal_request_preserves_image_data() {
    let image = format!("data:image/png;base64,{}", "A".repeat(11 * 1024 * 1024));
    let body = Value::object([(
        "messages",
        Value::Array(vec![Value::object([
            ("role", Value::string("user")),
            (
                "content",
                Value::Array(vec![
                    Value::object([
                        ("type", Value::string("text")),
                        ("text", Value::string("What is shown?")),
                    ]),
                    Value::object([
                        ("type", Value::string("image_url")),
                        ("image_url", Value::object([("url", Value::string(image))])),
                    ]),
                ]),
            ),
        ])]),
    )])
    .encode();
    assert!(body.len() > 10 * 1024 * 1024);
    let (_, received) = round_trip(&body);
    assert_eq!(received, body.as_bytes());
}

fn transport_output(stdout: &[u8], stderr: &[u8], exit: i32) -> crate::process::Output {
    crate::process::Output {
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
        exit_code: Some(exit),
        input_error: None,
        timed_out: false,
        stdout_bytes: stdout.len(),
        stderr_bytes: stderr.len(),
        stdout_truncated: false,
        cancelled: false,
    }
}

fn finish_response(
    api: &Api,
    output: crate::process::Output,
    status: Option<u16>,
    body: Vec<u8>,
    retry_after: Option<Duration>,
) -> Result<String, Failure> {
    crate::backend::headers::finish(
        "OpenRouter",
        output,
        status,
        body,
        None,
        retry_after,
        &api.redactor(),
        |status, text| {
            let parsed = json::parse(text).unwrap_or(Value::Null);
            api.failure(&parsed, status)
        },
    )
    .map(|response| response.body)
}

#[test]
fn request_failures_retain_native_http_and_status_diagnostics() {
    let api = Api::fixture("http://127.0.0.1:1/chat/completions");
    let native = finish_response(
        &api,
        transport_output(b"", b"native diagnostic", 26),
        None,
        Vec::new(),
        None,
    )
    .unwrap_err();
    for detail in ["exit 26", "native diagnostic"] {
        assert!(native.message.contains(detail));
    }
    let delay = Some(Duration::from_secs(2));
    let http = finish_response(
        &api,
        transport_output(b"", b"", 0),
        Some(503),
        b"{\"error\":{\"message\":\"overloaded\"}}".to_vec(),
        delay,
    )
    .unwrap_err();
    assert_eq!(http.kind, crate::backend::FailureKind::Temporary);
    assert_eq!(http.retry_after, delay);
    assert!(http.message.contains("HTTP 503"));
    assert!(http.message.contains("overloaded"));
    let invalid = finish_response(
        &api,
        transport_output(b"", b"", 0),
        Some(200),
        vec![0xff],
        None,
    )
    .unwrap_err();
    assert!(invalid.message.contains("invalid UTF-8"));
}

#[test]
fn native_http_failure_preserves_safe_diagnostic() {
    let api = Api::fixture("http://127.0.0.1:1/chat/completions");
    let output = transport_output(b"", b"Native HTTP request failed: SocketException", 1);
    let error = finish_response(&api, output, None, Vec::new(), None).unwrap_err();
    assert!(error.message.contains("native HTTP (exit 1)"));
    assert!(error.message.contains("SocketException"));
}

#[test]
fn invalid_native_request_is_terminal() {
    let api = Api::fixture("http://127.0.0.1:1/chat/completions");
    let output = transport_output(b"", b"Native HTTP request header is invalid", 1);
    assert_eq!(
        finish_response(&api, output, None, Vec::new(), None)
            .unwrap_err()
            .kind,
        crate::backend::FailureKind::Terminal
    );
}

#[test]
fn native_transport_failure_is_temporary() {
    let api = Api::fixture("http://127.0.0.1:1/chat/completions");
    let output = transport_output(b"", b"Native HTTP receive failed", 2);
    assert_eq!(
        finish_response(&api, output, None, Vec::new(), None)
            .unwrap_err()
            .kind,
        crate::backend::FailureKind::Temporary
    );
}

#[test]
fn a_connection_lost_before_the_response_can_be_retried() {
    let server = Server::start(|listener, stop| {
        let stream = server::accept(&listener, &stop).unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        // The whole request arrived; the response is lost with the connection.
        reader.read_exact(&mut [0; 2]).unwrap();
    });
    let api = Api::fixture(&format!("{}/chat/completions", server.endpoint));
    let failure = api
        .raw("POST", "/chat/completions", Some("{}"), &mut |_| Ok(()))
        .unwrap_err();
    assert_eq!(
        failure.kind,
        crate::backend::FailureKind::Temporary,
        "{}",
        failure.message
    );
    assert!(
        failure.message.contains("native HTTP"),
        "{}",
        failure.message
    );
    server.finish();
}
