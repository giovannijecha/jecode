//! Independent reads share a model response, not an outcome or a page budget.
use super::*;
use crate::{
    json::{self, Value},
    mode::Mode,
    test_support::{Directory, HttpFixture, completion, link_directory, tool_call},
};
use std::fs;

fn results(messages: &[Value]) -> Vec<(&str, Value)> {
    messages
        .iter()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|m| {
            (
                m.get("tool_call_id").unwrap().as_str().unwrap(),
                json::parse(m.get("content").unwrap().as_str().unwrap()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn independent_reads_keep_their_windows_failures_and_order_through_resume() {
    let home = Directory::new();
    let project = Directory::new();
    let outside = Directory::new();
    fs::write(project.path().join("file"), "first\r\nαsecond\r\nthird").unwrap();
    fs::write(outside.path().join("file"), "outside marker").unwrap();
    link_directory(outside.path(), &project.path().join("link"));
    for mode in [Mode::Inspect, Mode::Full] {
        let calls = vec![
            tool_call(
                "line",
                "read",
                Value::object([
                    ("path", Value::string("file")),
                    ("offset", Value::number(2)),
                    ("limit", Value::number(1)),
                ]),
            ),
            tool_call(
                "missing",
                "read",
                Value::object([("path", Value::string("missing"))]),
            ),
            tool_call(
                "external",
                "read",
                Value::object([("path", Value::string("link/file"))]),
            ),
            tool_call(
                "byte",
                "read",
                Value::object([
                    ("path", Value::string("file")),
                    ("offset", Value::number(2)),
                    ("byte_offset", Value::number(2)),
                    ("limit", Value::number(1)),
                ]),
            ),
        ];
        let server = HttpFixture::new(vec![
            (200, completion("", calls)),
            (200, completion("Done", vec![])),
        ]);
        let mut agent = Agent::new(
            OpenRouter::fixture(server.endpoint.clone()),
            Tools::new(project.path()).unwrap(),
        );
        agent.enable_sessions(home.path()).unwrap();
        agent.modes().set(mode).unwrap();
        agent
            .run_turn("Compare the source windows", &mut |_| Ok(()))
            .unwrap();
        let requests = server.finish();
        let body = &requests[1].body;
        let replies = results(body.get("messages").unwrap().as_array().unwrap());
        assert_eq!(
            replies.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            ["line", "missing", "external", "byte"]
        );
        assert_eq!(
            replies[0].1.get("content").and_then(Value::as_str),
            Some("2: αsecond\r\n")
        );
        assert!(replies[1].1.get("error").is_some());
        if mode == Mode::Inspect {
            assert_eq!(
                replies[2].1.get("outcome").and_then(Value::as_str),
                Some("unavailable")
            );
            assert!(!body.encode().contains("outside marker"));
        } else {
            assert_eq!(
                replies[2].1.get("content").and_then(Value::as_str),
                Some("1: outside marker")
            );
        }
        assert_eq!(
            replies[3].1.get("content").and_then(Value::as_str),
            Some("2: second\r\n")
        );
        let id = agent.sessions().unwrap().id();
        drop(agent);
        let mut resumed = Agent::new(
            OpenRouter::fixture("http://127.0.0.1:1".into()),
            Tools::new(project.path()).unwrap(),
        );
        resumed.enable_sessions(home.path()).unwrap();
        resumed.resume(&id).unwrap();
        assert_eq!(results(&resumed.messages.lock().unwrap()), replies);
    }
}

#[test]
fn independent_reads_have_no_shared_inline_cutoff() {
    let project = Directory::new();
    let source = "x".repeat(55_000);
    fs::write(project.path().join("a"), &source).unwrap();
    fs::write(project.path().join("b"), &source).unwrap();
    let calls =
        ["a", "b"].map(|p| tool_call(p, "read", Value::object([("path", Value::string(p))])));
    let server = HttpFixture::new(vec![
        (200, completion("", calls.into())),
        (200, completion("Done", vec![])),
    ]);
    let mut client = OpenRouter::fixture(server.endpoint.clone());
    client.fixture_limits(128_000, Some(4096));
    let mut agent = Agent::new(client, Tools::new(project.path()).unwrap());
    agent
        .run_turn("Inspect both files", &mut |_| Ok(()))
        .unwrap();
    let requests = server.finish();
    let replies = results(
        requests[1]
            .body
            .get("messages")
            .unwrap()
            .as_array()
            .unwrap(),
    );
    assert_eq!(replies.len(), 2);
    for (_, result) in replies {
        assert_eq!(
            result
                .get("content")
                .unwrap()
                .as_str()
                .unwrap()
                .strip_prefix("1: "),
            Some(source.as_str())
        );
        assert!(result.get("result_file").is_none());
    }
}

#[test]
fn retired_paths_never_silently_run_a_subset() {
    let project = Directory::new();
    fs::write(project.path().join("file"), "private marker").unwrap();
    let agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    for args in [
        r#"{"paths":["file"]}"#,
        r#"{"path":"file","paths":["missing"]}"#,
        r#"{"path":"history:requests","paths":["file"]}"#,
        r#"{"path":"skill:audit","paths":"[\"file\"]"}"#,
    ] {
        let call = ToolCall {
            id: "invalid".into(),
            name: "read".into(),
            arguments: args.into(),
        };
        for result in [agent.execute_tool(&call), agent.tools.execute("read", args)] {
            assert!(
                result
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap()
                    .contains("one read per path")
            );
            assert!(result.get("content").is_none());
        }
    }
}
