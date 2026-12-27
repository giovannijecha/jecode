use super::*;
use crate::backend::{FailureKind, FailureReason, Service};
use crate::test_support::server::{Server, accept};
use crate::test_support::{HttpFixture, Response};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn expired_session(refresh_endpoint: &str) -> Session {
    let mut session = Session::fixture("old-access");
    let files = session.store.files();
    let mut record = files.record(&session.id).unwrap();
    record.expires_at = 0;
    files.save_record(&record).unwrap();
    session.fixture_refresh_endpoint = Some(refresh_endpoint.into());
    session
}

#[test]
fn refresh_quota_overrides_rate_limit_type() {
    let error =
        crate::json::parse(r#"{"error":{"type":"rate_limit_error","code":"insufficient_quota"}}"#)
            .unwrap();
    let identity = HttpFixture::new(vec![(429, error)]);
    let failure = expired_session(&identity.endpoint)
        .access_token(&Cancellation::default())
        .unwrap_err();
    assert_eq!(failure.kind, FailureKind::Terminal);
    assert_eq!(failure.reason, None);
    identity.finish();
}

#[test]
fn refresh_rejections_preserve_recovery_classification_and_record() {
    for (status, error, kind, reason, clears) in [
        (
            429,
            "rate_limit_error",
            FailureKind::Temporary,
            Some(FailureReason::RateLimited),
            false,
        ),
        (503, "overloaded_error", FailureKind::Temporary, None, false),
        (503, "", FailureKind::Terminal, None, false),
        (503, "unknown_failure", FailureKind::Terminal, None, false),
        (
            429,
            "insufficient_quota",
            FailureKind::Terminal,
            None,
            false,
        ),
        (
            502,
            "ambiguous_gateway_failure",
            FailureKind::Terminal,
            None,
            false,
        ),
        (400, "invalid_grant", FailureKind::Terminal, None, true),
    ] {
        let identity = HttpFixture::streaming(vec![Response::Http(
            status,
            vec![("Retry-After".into(), "11".into())],
            if error.is_empty() {
                crate::json::Value::object([])
            } else {
                crate::json::parse(&format!(
                    r#"{{"error":{{"type":"{error}","message":"sensitive-fixture-text"}}}}"#
                ))
                .unwrap()
            },
        )]);
        let session = expired_session(&identity.endpoint);
        let catalog = HttpFixture::new(vec![]);
        let api = crate::backend::anthropic::Api::fixture(session.clone(), &catalog.endpoint);
        let failure = api
            .create("fixture-model".into())
            .unwrap()
            .prepare_turn()
            .unwrap_err();
        assert_eq!(failure.kind, kind, "{error}: {failure:?}");
        assert_eq!(failure.reason, reason, "{error}: {failure:?}");
        if failure.kind == FailureKind::Temporary {
            assert_eq!(failure.retry_after, Some(Duration::from_secs(11)));
        }
        assert!(!failure.message.contains("sensitive-fixture-text"));
        assert!(failure.diagnostic.is_none());
        assert_eq!(
            session
                .store
                .files()
                .record(&session.id)
                .unwrap()
                .refresh_token,
            if clears { "" } else { "fixture-refresh" }
        );
        assert!(catalog.finish().is_empty());
        let requests = identity.finish();
        assert_eq!(
            requests[0]
                .body
                .get("refresh_token")
                .and_then(crate::json::Value::as_str),
            Some("fixture-refresh")
        );
    }
}

fn read_refresh_request(stream: &TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().unwrap();
        }
    }
    assert!(length <= 4096);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let json = crate::json::parse(std::str::from_utf8(&body).unwrap()).unwrap();
    assert_eq!(
        json.get("refresh_token")
            .and_then(crate::json::Value::as_str),
        Some("fixture-refresh")
    );
}

#[test]
fn rotated_credentials_survive_in_flight_cancellation() {
    let cancel = Cancellation::default();
    let remote_cancel = cancel.clone();
    let server = Server::start(move |listener, stop| {
        let mut stream = accept(&listener, &stop).unwrap();
        read_refresh_request(&stream);
        remote_cancel.cancel();
        let response = r#"{"access_token":"rotated-access","refresh_token":"rotated-refresh","expires_in":3600}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        drop(stream);
        assert!(
            accept(&listener, &stop).is_err(),
            "refresh was posted twice"
        );
    });
    let session = expired_session(&server.endpoint);
    let failure = session.access_token(&cancel).unwrap_err();
    server.finish();
    assert_eq!(failure.kind, FailureKind::Terminal);
    assert_eq!(failure.message, "Operation cancelled");
    let saved = session.store.files().record(&session.id).unwrap();
    assert_eq!(saved.refresh_token, "rotated-refresh");
    assert_eq!(saved.access_token, "rotated-access");
    let reopened = session.store.session(&session.id).unwrap();
    assert_eq!(
        reopened.access_token(&Cancellation::default()).unwrap(),
        "rotated-access"
    );
}

#[test]
fn lost_refresh_response_is_terminal_and_does_not_clear_credentials() {
    let server = Server::start(move |listener, stop| {
        let stream = accept(&listener, &stop).unwrap();
        read_refresh_request(&stream);
        // Request bytes reached the endpoint, but no response comes back.
        drop(stream);
        assert!(
            accept(&listener, &stop).is_err(),
            "ambiguous refresh was replayed"
        );
    });
    let session = expired_session(&server.endpoint);
    let failure = session.access_token(&Cancellation::default()).unwrap_err();
    server.finish();
    assert_eq!(failure.kind, FailureKind::Terminal);
    assert!(
        failure
            .message
            .contains("Could not complete Claude identity request")
    );
    let record = session.store.files().record(&session.id).unwrap();
    assert_eq!(record.refresh_token, "fixture-refresh");
    assert_eq!(record.access_token, "old-access");
}

#[test]
fn cleared_active_account_is_not_available_for_inference() {
    let directory = crate::test_support::Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let account =
        Store::fixture_account(directory.path().to_path_buf(), "fixture-access-token").unwrap();
    let files = store.files();
    let mut record = files.record(&account.id).unwrap();
    record.clear();
    files.save_record(&record).unwrap();

    assert!(
        !store
            .session(&account.id)
            .unwrap()
            .account()
            .unwrap()
            .enabled
    );
    assert!(store.active().unwrap().is_none());
}

#[test]
fn credentials_persist_and_sign_out_removes_local_tokens() {
    let directory = crate::test_support::Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let account =
        Store::fixture_account(directory.path().to_path_buf(), "test-access-token").unwrap();
    let session = store.session(&account.id).unwrap();
    assert_eq!(session.id(), "fixture-account");
    assert_eq!(session.identity(), account.id);
    assert_eq!(
        session.access_token(&Cancellation::default()).unwrap(),
        "test-access-token"
    );
    store.activate(session.id()).unwrap();
    assert!(store.active().unwrap().is_some());
    assert_eq!(session.sign_out(&Cancellation::default()).unwrap(), None);
    assert!(
        !store
            .session(session.id())
            .unwrap()
            .account()
            .unwrap()
            .enabled
    );
    assert!(store.active().unwrap().is_none());
    assert!(session.access_token(&Cancellation::default()).is_err());
}

#[test]
fn account_lock_serializes_access() {
    let directory = crate::test_support::Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    let first = store.files().lock(&Cancellation::default()).unwrap();
    let cancel = Cancellation::default();
    let waiting = cancel.clone();
    let second = store.clone();
    let worker = std::thread::spawn(move || second.files().lock(&waiting).map(|_| ()));
    std::thread::sleep(std::time::Duration::from_millis(100));
    cancel.cancel();
    assert_eq!(worker.join().unwrap(), Err("Operation cancelled".into()));
    drop(first);
    assert!(store.files().lock(&Cancellation::default()).is_ok());
}

#[test]
fn stored_account_is_redacted_even_when_signed_out() {
    let directory = crate::test_support::Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    Store::fixture_account(directory.path().to_path_buf(), "test-access-token").unwrap();
    let redactor = store.redactor().unwrap();
    assert!(
        !redactor
            .text("test-access-token")
            .contains("test-access-token")
    );
}

#[test]
fn malformed_account_is_counted_without_hiding_valid_accounts() {
    let directory = crate::test_support::Directory::new();
    let store = Store::new(directory.path().to_path_buf());
    Store::fixture_account(directory.path().to_path_buf(), "test-access-token").unwrap();
    std::fs::write(
        directory
            .path()
            .join("accounts/anthropic/account-invalid.json"),
        "not-json",
    )
    .unwrap();
    let invalid = store.register_secrets(&Redactor::empty()).unwrap();
    assert_eq!(invalid, 1);
    assert_eq!(store.accounts().unwrap().len(), 1);
}
