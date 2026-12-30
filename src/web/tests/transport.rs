use super::super::transport::Options;
use super::{
    area, execute,
    http::{Reply, site},
    run, server,
};
use crate::{
    cancel::Cancellation,
    json::Value,
    test_support::server::{Server, accept},
};
use std::{fs, io::Write, net::TcpListener, time::Duration};

fn header_options(value: &str) -> Result<Options, String> {
    Options::from(&Value::object([(
        "headers",
        Value::object([("X-Fixture", Value::string(value))]),
    )]))
}

#[test]
fn request_header_validation_rejects_unsupported_characters() {
    for value in [
        "caf\u{e9}",
        "\u{2603}",
        "\u{7f}",
        "\0",
        "\u{1f}",
        "\r",
        "\n",
    ] {
        assert!(header_options(value).is_err(), "accepted {value:?}");
    }
}

#[test]
fn request_header_validation_accepts_ascii_and_tab() {
    for value in ["", "plain\ttext", " ~"] {
        let options = header_options(value).unwrap();
        assert_eq!(
            options.headers,
            [("X-Fixture".to_string(), value.to_string())]
        );
    }
}

#[test]
fn head_finishes_without_reading_the_advertised_body() {
    let server = site(|_| Reply::page("x".repeat(1000)));
    let (_home, _project, area) = area();
    let result = run(
        &area,
        vec![
            ("action", Value::string("fetch")),
            ("url", Value::string(&server.endpoint)),
            ("method", Value::string("HEAD")),
        ],
    );
    assert_eq!(result.get("status").and_then(Value::as_usize), Some(200));
    assert!(result.get("preview").is_none());
    assert_eq!(server.finish()[0].method, "HEAD");
}

#[test]
fn post_redirect_switches_to_get_for_301_302_303_and_retains_body_for_307_308() {
    for status in [301, 302, 303, 307, 308] {
        let server = site(move |request| {
            if request.path == "/start" {
                Reply::redirect(status, "/done")
            } else {
                Reply::page("done")
            }
        });
        let (_home, _project, area) = area();
        run(
            &area,
            vec![
                ("action", Value::string("fetch")),
                ("url", Value::string(format!("{}/start", server.endpoint))),
                ("method", Value::string("POST")),
                ("body", Value::string("literal @ bytes")),
                (
                    "headers",
                    Value::object([
                        ("Content-Length", Value::string("15")),
                        ("Content-Type", Value::string("text/plain")),
                    ]),
                ),
            ],
        );
        let requests = server.finish();
        assert_eq!(requests.len(), 2, "{status}: {requests:?}");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].body, b"literal @ bytes");
        if status <= 303 {
            assert_eq!(requests[1].method, "GET", "{status}");
            assert!(requests[1].body.is_empty());
            assert_eq!(requests[1].header("Content-Type"), None);
        } else {
            assert_eq!(requests[1].method, "POST", "{status}");
            assert_eq!(requests[1].body, b"literal @ bytes");
        }
    }
}

#[test]
fn fetch_redirect_keeps_headers_at_the_requested_origin() {
    let foreign = site(|_| Reply::page("foreign"));
    let target = foreign.endpoint.clone();
    let server = site(move |request| match request.path.as_str() {
        "/start" => Reply::redirect(302, "/local"),
        _ => Reply::redirect(302, format!("{target}/done")),
    });
    let (_home, _project, area) = area();
    run(
        &area,
        vec![
            ("action", Value::string("fetch")),
            ("url", Value::string(format!("{}/start", server.endpoint))),
            (
                "headers",
                Value::object([("X-Private-Key", Value::string("fixture"))]),
            ),
        ],
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.header("X-Private-Key") == Some("fixture"))
    );
    assert_eq!(foreign.finish()[0].header("X-Private-Key"), None);
}

#[test]
fn custom_body_method_changes_to_get_on_303_but_not_307() {
    for status in [303, 307] {
        let server = site(move |request| {
            if request.path == "/start" {
                Reply::redirect(status, "/done")
            } else {
                Reply::page("ok")
            }
        });
        let (_home, _project, area) = area();
        run(
            &area,
            vec![
                ("action", Value::string("fetch")),
                ("url", Value::string(format!("{}/start", server.endpoint))),
                ("method", Value::string("PATCH")),
                ("body", Value::string("patch")),
            ],
        );
        let requests = server.finish();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].body, b"patch");
        assert_eq!(
            requests[1].method,
            if status == 303 { "GET" } else { "PATCH" }
        );
        assert_eq!(
            requests[1].body,
            if status == 303 { &b""[..] } else { b"patch" }
        );
    }
}

#[test]
fn empty_post_and_custom_method_reach_the_server() {
    let server = site(|_| Reply::page("ok"));
    let (_home, _project, area) = area();
    for method in ["POST", "PATCH", "GET"] {
        run(
            &area,
            vec![
                ("action", Value::string("fetch")),
                ("url", Value::string(&server.endpoint)),
                ("method", Value::string(method)),
            ],
        );
    }
    assert_eq!(
        server
            .finish()
            .iter()
            .map(|request| request.method.as_str())
            .collect::<Vec<_>>(),
        ["POST", "PATCH", "GET"]
    );
}

/// Downloads from `serve` and checks what every interrupted transfer reports:
/// no secrets, no saved path and no partial file. Returns the result and the
/// wall time of the call.
fn interrupted_download(
    serve: impl FnOnce(TcpListener, Cancellation) + Send + 'static,
    timeout_seconds: usize,
) -> (Value, Duration) {
    let server = Server::start(serve);
    let (_home, _project, area) = area();
    let arguments = Value::object([
        ("action", Value::string("download")),
        (
            "url",
            Value::string(format!("{}/file?signature=private-query", server.endpoint)),
        ),
        (
            "headers",
            Value::object([("Authorization", Value::string("Bearer private-header"))]),
        ),
        ("timeout_seconds", Value::number(timeout_seconds)),
    ]);
    let started = std::time::Instant::now();
    let result = execute(&area, &arguments, &Cancellation::default()).unwrap();
    let elapsed = started.elapsed();
    server.finish();
    let error = result.get("error").and_then(Value::as_str).unwrap();
    assert!(error.starts_with("HTTP transfer failed:"), "{error}");
    assert_eq!(
        result.get("timeout_seconds"),
        Some(&Value::number(timeout_seconds))
    );
    assert!(elapsed_ms(&result) as u128 <= elapsed.as_millis());
    let encoded = result.encode();
    assert!(!encoded.contains("private-") && !encoded.contains("127.0.0.1"));
    assert!(result.get("path").is_none());
    assert_eq!(
        fs::read_dir(area.path().join("web/fetches"))
            .unwrap()
            .count(),
        0
    );
    (result, elapsed)
}

fn elapsed_ms(result: &Value) -> usize {
    result.get("elapsed_ms").and_then(Value::as_usize).unwrap()
}

/// One response written at once, then a stall until the client gives up or an
/// immediate disconnect.
fn single_response(response: Vec<u8>, stall: bool) -> Value {
    let (result, elapsed) = interrupted_download(
        move |listener, stop| {
            let mut stream = accept(&listener, &stop).unwrap();
            server::read_request(&mut stream).unwrap();
            stream.write_all(&response).unwrap();
            if stall {
                let _ = stop.wait(Duration::from_secs(5));
            }
        },
        1,
    );
    let error = result.get("error").and_then(Value::as_str).unwrap();
    assert_eq!(error.contains("timed out"), stall, "{error}");
    if stall {
        assert!(
            elapsed_ms(&result) >= 900 && elapsed < Duration::from_secs(2),
            "{elapsed:?}: {result:?}"
        );
    }
    result
}

#[test]
fn download_timeout_before_headers_has_no_body_length() {
    let result = single_response(Vec::new(), true);
    assert_eq!(result.get("phase"), Some(&Value::string("before_headers")));
    assert_eq!(result.get("bytes_received"), Some(&Value::number(0)));
    assert_eq!(result.get("expected_bytes"), Some(&Value::Null));
}

#[test]
fn download_timeout_and_disconnect_report_partial_body() {
    for stall in [true, false] {
        let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nSet-Cookie: private-cookie\r\nConnection: close\r\n\r\n".to_vec();
        response.extend_from_slice(&[b'x'; 1024]);
        let result = single_response(response, stall);
        assert_eq!(result.get("phase"), Some(&Value::string("body")));
        assert_eq!(result.get("bytes_received"), Some(&Value::number(1024)));
        assert_eq!(result.get("expected_bytes"), Some(&Value::number(4096)));
    }
}

#[test]
fn download_timeout_after_headers_distinguishes_an_unknown_length() {
    let result = single_response(
        b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec(),
        true,
    );
    assert_eq!(result.get("phase"), Some(&Value::string("before_body")));
    assert_eq!(result.get("bytes_received"), Some(&Value::number(0)));
    assert_eq!(result.get("expected_bytes"), Some(&Value::Null));
}

#[test]
fn an_interrupted_redirect_reports_its_last_response_within_one_budget() {
    let (result, _) = interrupted_download(
        |listener, stop| {
            let mut first = accept(&listener, &stop).unwrap();
            server::read_request(&mut first).unwrap();
            let _ = stop.wait(Duration::from_secs(1));
            first
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 64\r\nConnection: close\r\n\r\n")
                .unwrap();
            first.write_all(&[b'r'; 64]).unwrap();
            drop(first);
            let mut second = accept(&listener, &stop).unwrap();
            server::read_request(&mut second).unwrap();
            second
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabc")
                .unwrap();
            let _ = stop.wait(Duration::from_secs(5));
        },
        2,
    );
    // The redirect's own 64 body bytes are not part of the failed response.
    assert_eq!(result.get("phase"), Some(&Value::string("body")));
    assert_eq!(result.get("bytes_received"), Some(&Value::number(3)));
    assert_eq!(result.get("expected_bytes"), Some(&Value::number(10)));
    // A fresh budget per hop would stop near 3 s instead of 2 s.
    let ms = elapsed_ms(&result);
    assert!((1_900..2_800).contains(&ms), "{result:?}");
}

#[test]
fn non_redirect_responses_ignore_unparseable_location_headers() {
    let (_home, _workspace, area) = area();
    let server = Server::start(|listener, stop| {
        let mut stream = accept(&listener, &stop).unwrap();
        server::read_request(&mut stream).unwrap();
        stream
            .write_all(
                b"HTTP/1.1 201 Created\r\nLocation: urn:example:item 1\r\nContent-Type: text/plain\r\nContent-Length: 7\r\nConnection: close\r\n\r\ncreated",
            )
            .unwrap();
    });
    let result = execute(
        &area,
        &Value::object([
            ("action", Value::string("download")),
            ("url", Value::string(format!("{}/items", server.endpoint))),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("status"), Some(&Value::number(201)));
    assert_eq!(result.get("bytes"), Some(&Value::number(7)));
    server.finish();
}

#[test]
fn non_string_method_is_rejected() {
    let (_home, _workspace, area) = area();
    let error = execute(
        &area,
        &Value::object([
            ("action", Value::string("fetch")),
            ("url", Value::string("http://127.0.0.1:1/")),
            ("method", Value::number(123)),
        ]),
        &Cancellation::default(),
    )
    .unwrap_err();
    assert!(error.contains("method"), "{error}");
}
