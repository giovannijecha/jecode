use super::*;
use crate::test_support::server::{self, Server};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Command;

#[test]
fn wire_url_escapes_rejected_bytes_and_keeps_escapes() {
    assert_eq!(
        wire_url("https://Example.com:8443/a|b/caffè?q={x}^&p=%2F&bad=%zz#f"),
        "https://Example.com:8443/a%7Cb/caff%C3%A8?q=%7Bx%7D%5E&p=%2F&bad=%25zz#f"
    );
    assert_eq!(wire_url("http://[::1]:80"), "http://[::1]:80");
    assert_eq!(wire_url("http://h/a[1]%4"), "http://h/a%5B1%5D%254");
}

#[test]
fn child_fixture() {
    let Ok(url) = std::env::var("JECODE_HTTP_CHILD_FIXTURE") else {
        return;
    };
    let mut decoder = Decoder::default();
    let mut body = Vec::new();
    let output = run(
        Request {
            url: &url,
            method: "POST",
            headers: &[("X-Fixture-Request", "seen")],
            body: Some(b"pay\nload\0\r\n"),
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
    if let Ok(expected) = std::env::var("JECODE_HTTP_EXPECT_ERROR") {
        assert_eq!(output.exit_code, Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&expected),
            "{:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(decoder.status, Some(200));
    assert_eq!(decoder.header("X-Fixture-Response"), Some("passed"));
    assert_eq!(body, b"ok");
}

#[test]
fn invalid_proxy_does_not_fall_back_to_another_route() {
    for (proxy, expected) in [
        (
            "https://proxy.invalid:443",
            "Native HTTP supports only http:// proxies",
        ),
        (
            "http://user@proxy.invalid",
            "Native HTTP proxy address is invalid",
        ),
    ] {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "http::tests::child_fixture"])
            .env("JECODE_HTTP_CHILD_FIXTURE", "https://example.invalid/")
            .env("JECODE_HTTP_EXPECT_ERROR", expected)
            .env("HTTPS_PROXY", proxy)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn unsupported_https_proxy_is_a_terminal_native_failure() {
    let mut command = Command::new(crate::native::helper("http").unwrap());
    crate::auth::isolate_environment(&mut command)
        .env("HTTPS_PROXY", "https://proxy.invalid:443")
        .env("NO_PROXY", "")
        .env("no_proxy", "");
    let input = wire_request(&Request {
        url: "https://example.invalid/",
        method: "POST",
        headers: &[],
        body: Some(b"{}"),
        timeout: Some(Duration::from_secs(2)),
        idle: None,
        output_limit: 0,
    });
    let output = crate::process::run(
        &mut command,
        Some(input),
        Some(Duration::from_secs(2)),
        4096,
        &Cancellation::default(),
    )
    .unwrap();
    // The adapter reports in frames, then ends with its stdin: 'E' is permanent.
    let message = b"Native HTTP supports only http:// proxies";
    let start = output
        .stdout
        .windows(message.len())
        .position(|part| part == message)
        .unwrap();
    assert_eq!(output.stdout[start - 5], b'E');
    assert_eq!(output.exit_code, Some(0));
}

#[test]
fn native_transport_ignores_curl_override_and_path() {
    let server = Server::start(|listener, stop| {
        let mut stream = server::accept(&listener, &stop).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut length = 0;
        let mut fixture = false;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                }
                if name.eq_ignore_ascii_case("x-fixture-request") {
                    fixture = value.trim() == "seen";
                }
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nX-Fixture-Response: passed\r\nContent-Length: 2\r\n\r\nok",
            )
            .unwrap();
        (first, fixture, body)
    });
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "http::tests::child_fixture"])
        .env("JECODE_HTTP_CHILD_FIXTURE", &server.endpoint)
        .env("JECODE_CURL", "C:/missing/curl")
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    let (first, fixture, body) = server.finish();
    assert_eq!(first, "POST / HTTP/1.1\r\n");
    assert!(fixture);
    assert_eq!(body, b"pay\nload\0\r\n");
}

#[test]
fn ipv6_loopback_connects_without_proxy() {
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;
    let Ok(listener) = TcpListener::bind("[::1]:0") else {
        return;
    };
    let endpoint = format!("http://[::1]:{}/", listener.local_addr().unwrap().port());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let started = Instant::now();
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Winsock can inherit the listener's nonblocking mode.
                    stream.set_nonblocking(false).unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut line = String::new();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                    }
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .unwrap();
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(started.elapsed() < Duration::from_secs(5));
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("IPv6 loopback accept failed: {error}"),
            }
        }
    });
    let mut decoder = Decoder::default();
    let mut body = Vec::new();
    let output = run(
        Request {
            url: &endpoint,
            method: "GET",
            headers: &[],
            body: None,
            timeout: Some(Duration::from_secs(5)),
            idle: None,
            output_limit: 4096,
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
        "stdout={:?} stderr={:?} input={:?}",
        output.stdout,
        output.stderr,
        output.input_error
    );
    server.join().unwrap();
    assert_eq!(decoder.status, Some(200));
    assert_eq!(body, b"ok");
}

#[test]
fn native_http_finishes_framed_responses_before_the_peer_closes() {
    for length in [0, 2, 65_537] {
        let expected = vec![b'x'; length];
        let response = expected.clone();
        let server = Server::start(move |listener, stop| {
            let mut stream = server::accept(&listener, &stop).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                response.len()
            )
            .unwrap();
            stream.write_all(&response).unwrap();
            stream.flush().unwrap();
            // The client must finish before the fixture releases the socket.
            while stop.wait(Duration::from_millis(20)).is_ok() {}
        });
        let mut decoder = Decoder::default();
        let mut body = Vec::new();
        let output = run(
            Request {
                url: &server.endpoint,
                method: "GET",
                headers: &[],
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
        server.finish();
        assert_eq!(
            output.exit_code,
            Some(0),
            "stdout={:?} stderr={:?}",
            output.stdout,
            output.stderr
        );
        assert_eq!(decoder.status, Some(200));
        assert_eq!(body, expected);
    }
}

#[test]
fn native_http_rejects_truncated_and_malformed_responses() {
    for reply in [
        &b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhi"[..],
        &b"invalid status\r\n\r\n"[..],
    ] {
        let case = String::from_utf8_lossy(reply).into_owned();
        let reply = reply.to_vec();
        let server = Server::start(move |listener, stop| {
            let mut stream = server::accept(&listener, &stop).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream.write_all(&reply).unwrap();
        });
        let output = run(
            Request {
                url: &server.endpoint,
                method: "GET",
                headers: &[],
                body: None,
                timeout: Some(Duration::from_secs(5)),
                idle: None,
                output_limit: 4096,
            },
            &Cancellation::default(),
            &mut |_| Ok(()),
        )
        .unwrap();
        server.finish();
        assert_ne!(
            output.exit_code,
            Some(0),
            "accepted malformed response: {case:?}"
        );
    }
}

#[test]
fn responses_without_bodies_keep_representation_lengths() {
    for (method, status, length) in [("GET", 304, 321), ("GET", 204, 0), ("HEAD", 200, 321)] {
        let reply = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        );
        let server = Server::start(move |listener, stop| {
            let mut stream = server::accept(&listener, &stop).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream.write_all(reply.as_bytes()).unwrap();
        });
        let mut decoder = Decoder::default();
        let mut body = Vec::new();
        let output = run(
            Request {
                url: &server.endpoint,
                method,
                headers: &[],
                body: None,
                timeout: Some(Duration::from_secs(5)),
                idle: None,
                output_limit: 4096,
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
        server.finish();
        assert_eq!(
            output.exit_code,
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(decoder.status, Some(status));
        assert!(body.is_empty());
    }
}

#[test]
fn native_transport_delivers_body_before_response_completes() {
    use std::sync::mpsc;
    use std::thread;

    let (release, resume) = mpsc::channel();
    let server = Server::start(move |listener, stop| {
        let mut stream = server::accept(&listener, &stop).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nfi")
            .unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
        stream.write_all(b"ni").unwrap();
    });

    let (first_body, observed) = mpsc::channel();
    let endpoint = server.endpoint.clone();
    let worker = thread::spawn(move || {
        let mut decoder = Decoder::default();
        let mut body = Vec::new();
        let output = run(
            Request {
                url: &endpoint,
                method: "GET",
                headers: &[],
                body: None,
                timeout: None,
                idle: Some(Duration::from_secs(5)),
                output_limit: 4096,
            },
            &Cancellation::default(),
            &mut |bytes| {
                decoder.feed(bytes, &mut |part| {
                    if !part.is_empty() {
                        let _ = first_body.send(());
                        body.extend_from_slice(part);
                    }
                    Ok(())
                })
            },
        )
        .unwrap();
        (output, decoder.status, body)
    });

    let first_arrived = observed.recv_timeout(Duration::from_secs(3)).is_ok();
    release.send(()).unwrap();
    let (output, status, body) = worker.join().unwrap();
    server.finish();
    assert!(first_arrived, "response body was buffered until completion");
    assert_eq!(output.exit_code, Some(0), "{:?}", output.stderr);
    assert_eq!(status, Some(200));
    assert_eq!(body, b"fini");
}

#[test]
#[ignore = "requires external HTTPS connectivity; no account credentials"]
fn trusted_https_uses_os_tls_policy() {
    let mut decoder = Decoder::default();
    let mut body = Vec::new();
    let output = run(
        Request {
            url: "https://example.com/",
            method: "GET",
            headers: &[],
            body: None,
            timeout: Some(Duration::from_secs(20)),
            idle: None,
            output_limit: 0,
        },
        &Cancellation::default(),
        &mut |bytes| {
            decoder.feed(bytes, &mut |part| {
                if body.len().saturating_add(part.len()) > 1024 * 1024 {
                    return Err("HTTPS fixture exceeded one megabyte".into());
                }
                body.extend_from_slice(part);
                Ok(())
            })
        },
    )
    .unwrap();
    assert_eq!(output.exit_code, Some(0), "{:?}", output.stderr);
    assert_eq!(decoder.status, Some(200));
    assert!(body.windows(14).any(|part| part == b"Example Domain"));

    let mut untrusted_bytes = Vec::new();
    let rejected = run(
        Request {
            url: "https://self-signed.badssl.com/",
            method: "GET",
            headers: &[],
            body: None,
            timeout: Some(Duration::from_secs(20)),
            idle: None,
            output_limit: 4096,
        },
        &Cancellation::default(),
        &mut |bytes| {
            untrusted_bytes.extend_from_slice(bytes);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        rejected.exit_code,
        Some(1),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert!(
        untrusted_bytes.is_empty(),
        "untrusted HTTPS delivered response bytes"
    );
    #[cfg(unix)]
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("TLS"),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
}

#[test]
fn wire_request_clamps_large_timeout_and_decoder_caps_single_frame_headers() {
    let request = wire_request(&Request {
        url: "http://127.0.0.1/",
        method: "GET",
        headers: &[],
        body: None,
        timeout: Some(Duration::from_secs(u64::MAX / 2)),
        idle: None,
        output_limit: 1024,
    });
    let text = std::str::from_utf8(&request).unwrap();
    let timeout_line = text.lines().nth(2).unwrap();
    assert_eq!(timeout_line, i32::MAX.to_string());

    let mut decoder = Decoder::default();
    let mut oversized = b"HTTP/1.1 200 OK\r\nX-Pad: ".to_vec();
    oversized.extend(std::iter::repeat_n(b'a', 64 * 1024));
    oversized.extend_from_slice(b"\r\n\r\nbody");
    let error = decoder.feed(&oversized, &mut |_| Ok(())).unwrap_err();
    assert!(error.contains("too large"), "{error}");
}
