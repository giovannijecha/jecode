use super::{Peer, Server, backend, header, reply, server};
use crate::{agent::Agent, events::Event, json::Value, test_support::Directory, tools::Tools};
use std::time::Duration;

#[test]
fn an_inactive_socket_before_the_first_update_retries_over_http() {
    check_retry(false);
}

#[test]
fn an_inactive_socket_after_partial_text_retries_over_http() {
    check_retry(true);
}

fn check_retry(partial: bool) {
    let fixture = Server::start(move |listener, stop| {
        let mut stalled = Peer::new(server::accept(&listener, &stop).unwrap());
        let socket_headers = stalled.upgrade();
        let mut socket_body = stalled.message().unwrap();
        if partial {
            stalled.send(&reply("Partial response.")[0]);
        }
        stalled
            .reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert!(stalled.message().is_none());
        drop(stalled);

        let mut retry = Peer::new(server::accept(&listener, &stop).unwrap());
        let (line, retry_headers) = retry.head();
        let mut events = reply("Completed retry.");
        events[2] = concat!(
            r#"{"type":"response.completed","response":{"status":"completed","output":[],"#,
            r#""usage":{"input_tokens":30,"output_tokens":7,"total_tokens":37,"#,
            r#""input_tokens_details":{"cached_tokens":12}}}}"#,
        )
        .into();
        if line.starts_with("GET /responses ") {
            retry.accept_upgrade(&retry_headers);
            retry.message().unwrap();
            for event in events {
                retry.send(&event);
            }
            return line;
        }
        assert!(line.starts_with("POST /responses "), "{line}");
        let http_body = retry.respond_http(&retry_headers, &events);
        let Value::Object(fields) = &mut socket_body else {
            panic!("expected a WebSocket request object");
        };
        assert_eq!(
            fields.remove("type"),
            Some(Value::string("response.create"))
        );
        fields.insert("stream".into(), Value::Bool(true));
        assert_eq!(socket_body, http_body);
        assert_eq!(
            header(&socket_headers, "session-id").unwrap(),
            header(&retry_headers, "session-id").unwrap(),
        );
        line
    });

    let mut client = backend(&fixture.endpoint);
    client.channel.get_mut().unwrap().fixture_silence_limit = Some(Duration::from_secs(1));
    let project = Directory::new();
    let home = Directory::new();
    let mut agent = Agent::new(client, Tools::new(project.path()).unwrap());
    agent.enable_sessions(home.path()).unwrap();
    let mut completed = Vec::new();
    agent
        .run_turn("Finish this request.", &mut |event| {
            if let Event::Message { text } = event {
                completed.push(text);
            }
            Ok(())
        })
        .unwrap();
    let retry = fixture.finish();
    assert!(
        retry.starts_with("POST /responses "),
        "retried with {retry}"
    );
    assert_eq!(completed, ["Completed retry."]);

    let session = agent.sessions().unwrap();
    let saved = session.store().fixture_load(&session.id()).unwrap();
    let attempts: Vec<_> = saved
        .events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("request_timing"))
        .collect();
    let [failed, successful] = attempts.as_slice() else {
        panic!("expected two attempts, got {}", attempts.len());
    };
    for (attempt, route, status) in [
        (failed, "socket", "failed"),
        (successful, "http", "complete"),
    ] {
        assert_eq!(
            attempt.get("transport").and_then(Value::as_str),
            Some(route)
        );
        assert_eq!(attempt.get("status").and_then(Value::as_str), Some(status));
    }
    for field in ["after_message", "request_bytes"] {
        let before_retry = failed.get(field).and_then(Value::as_usize).unwrap();
        assert_eq!(
            successful.get(field).and_then(Value::as_usize),
            Some(before_retry)
        );
    }
    assert_eq!(failed.get("input_tokens"), Some(&Value::Null));
    assert_eq!(
        failed
            .get("first_update_ms")
            .and_then(Value::as_usize)
            .is_some(),
        partial,
    );
    assert_eq!(successful.get("input_tokens"), Some(&Value::number(30)));
    assert_eq!(successful.get("cached_tokens"), Some(&Value::number(12)));
    let recovery = saved
        .events
        .iter()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("request_recovery"))
        .unwrap();
    assert_eq!(
        recovery.get("error").and_then(Value::as_str),
        Some("OpenAI connection became inactive"),
    );
}
