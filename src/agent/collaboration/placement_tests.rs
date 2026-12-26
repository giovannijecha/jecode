use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    cancel::Cancellation,
    conversation::ToolCall,
    test_support::{Directory, HttpFixture, completion, tool_call},
};

#[test]
fn a_wait_receipt_delivers_a_report_once_in_the_projected_window() {
    const REPORT: &str = "The fixture search found the expected file.";
    for batched in [false, true] {
        let project = Directory::new();
        let home = Directory::new();
        let fixture = HttpFixture::new(vec![(200, completion(REPORT, vec![]))]);
        let mut parent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(project.path()).unwrap(),
        );
        parent.enable_sessions(home.path()).unwrap();
        parent.agent_tool(&super::tests::create()).unwrap();
        let wait = Value::object([
            ("action", Value::string("wait")),
            ("id", Value::string("a1")),
            ("timeout_ms", Value::number(5000)),
        ]);
        let receipt = parent.agent_tool(&wait).unwrap();
        assert!(receipt.encode().contains(REPORT));
        let (name, arguments, result) = if batched {
            (
                "steps",
                Value::object([(
                    "steps",
                    Value::Array(vec![Value::object([
                        ("tool", Value::string("agent")),
                        ("arguments", wait),
                    ])]),
                )]),
                Value::object([(
                    "steps",
                    Value::Array(vec![Value::object([
                        ("tool", Value::string("agent")),
                        ("result", receipt),
                    ])]),
                )]),
            )
        } else {
            ("agent", wait, receipt)
        };
        let call = ToolCall {
            id: "wait-1".into(),
            name: name.into(),
            arguments: arguments.encode(),
        };
        let user = |text| {
            Value::object([
                ("role", Value::string("user")),
                ("content", Value::string(text)),
            ])
        };
        parent.messages.lock().unwrap().extend([
            user("Review the search work"),
            Value::object([
                ("role", Value::string("assistant")),
                ("content", Value::string("")),
                ("tool_calls", Value::Array(vec![call.value()])),
            ]),
        ]);
        parent.tool_result(&call, &result);

        let report_count = |messages: &[Value]| {
            messages
                .iter()
                .filter_map(|message| message.get("content").and_then(Value::as_str))
                .map(|content| content.matches(REPORT).count())
                .sum::<usize>()
        };
        let first = parent.transport_request();
        assert_eq!(report_count(&first.messages), 1, "batched: {batched}");
        for state in first.states {
            parent.context.anchor_state(state.before, state.text);
        }
        let retained_start = {
            let mut messages = parent.messages.lock().unwrap();
            let start = messages.len();
            messages.push(user("Continue with the review"));
            start
        };
        let next = parent.transport_request();
        assert!(next.messages.starts_with(&first.messages));
        assert_eq!(report_count(&next.messages), 1);
        let reviewed = append_review(&mut parent);
        assert_eq!(
            reviewed.get("kind").and_then(Value::as_str),
            Some("reviewed")
        );
        let after_review = parent.transport_request();
        assert!(after_review.messages.starts_with(&next.messages));
        assert_eq!(
            report_count(&after_review.messages),
            1,
            "batched: {batched}"
        );
        parent.context.from = retained_start;
        assert_eq!(report_count(&parent.transport_request().messages), 1);
        assert_eq!(fixture.finish().len(), 1);
    }
}

fn append_review(parent: &mut Agent) -> Value {
    let call = ToolCall {
        id: "review-1".into(),
        name: "agent".into(),
        arguments: Value::object([
            ("action", Value::string("review")),
            ("id", Value::string("a1")),
            ("report_version", Value::number(1)),
            (
                "note",
                Value::string("Verified the report against the fixture."),
            ),
        ])
        .encode(),
    };
    parent.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("assistant")),
        ("content", Value::string("")),
        ("tool_calls", Value::Array(vec![call.value()])),
    ]));
    let receipt = parent.execute_tool(&call);
    parent.tool_result(&call, &receipt);
    receipt
}

#[test]
fn review_keeps_report_text_until_the_complete_report_has_been_delivered() {
    let reports = [
        "The fixture result is complete.".to_owned(),
        format!("{}\nFinal evidence", "Fixture result. ".repeat(180)),
    ];
    for report in reports {
        let project = Directory::new();
        let home = Directory::new();
        let fixture = HttpFixture::new(vec![(200, completion(&report, vec![]))]);
        let mut parent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(project.path()).unwrap(),
        );
        parent.enable_sessions(home.path()).unwrap();
        parent.agent_tool(&super::tests::create()).unwrap();
        parent
            .collaboration()
            .wait(Some("a1"), Duration::from_secs(5), &Cancellation::default())
            .unwrap();
        let before = parent.transport_request();
        let full = before.messages.iter().any(|message| {
            message
                .get("content")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains(&report))
        });
        assert_eq!(full, report.chars().count() <= 2000);
        for state in before.states {
            parent.context.anchor_state(state.before, state.text);
        }

        let reviewed = append_review(&mut parent);
        let record = &reviewed.get("records").unwrap().as_array().unwrap()[0];
        assert_eq!(record.get("reviewed"), Some(&Value::Bool(true)));
        let text = record
            .get("report")
            .unwrap()
            .get("text")
            .and_then(Value::as_str);
        assert_eq!(text, (!full).then_some(report.as_str()));

        let inspect = parent
            .agent_tool(&Value::object([
                ("action", Value::string("inspect")),
                ("id", Value::string("a1")),
            ]))
            .unwrap();
        assert_eq!(
            inspect
                .get("report")
                .unwrap()
                .get("text")
                .and_then(Value::as_str),
            Some(report.as_str())
        );
        assert_eq!(fixture.finish().len(), 1);
    }
}

#[test]
fn inspect_recovers_closed_reports_after_compaction_and_resume() {
    use super::{recovery_tests::action, tests::create};

    const MARKER: &str = "Unique finding";
    for (long, wait) in [(false, false), (true, false), (true, true)] {
        let report = format!(
            "{MARKER}: {}end",
            "evidence ".repeat(if long { 300 } else { 1 })
        );
        let project = Directory::new();
        let home = Directory::new();
        let review = crate::json::parse(
            r#"{"action":"review","id":"a1","report_version":1,"note":"Checked","close":true}"#,
        )
        .unwrap();
        let mut responses = vec![(200, completion(&report, vec![]))];
        if wait {
            responses.push((
                200,
                completion("", vec![tool_call("wait", "agent", action("wait"))]),
            ));
        }
        responses.extend([
            (
                200,
                completion("", vec![tool_call("review", "agent", review)]),
            ),
            (200, completion("Reviewed", vec![])),
            (200, completion("Work complete", vec![])),
            (200, completion("Continuing", vec![])),
        ]);
        let fixture = HttpFixture::new(responses);
        let new_parent = || {
            let mut agent = Agent::new(
                OpenRouter::fixture(fixture.endpoint.clone()),
                Tools::new(project.path()).unwrap(),
            );
            agent.enable_sessions(home.path()).unwrap();
            agent
        };
        let mut parent = new_parent();
        parent.agent_tool(&create()).unwrap();
        parent.agent_tool(&action("wait")).unwrap();
        parent.run_turn("Review the work", &mut |_| Ok(())).unwrap();
        let messages = parent.transport_request().messages;
        let receipt = messages
            .iter()
            .rev()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .unwrap();
        let content = receipt.get("content").unwrap().as_str().unwrap();
        assert_eq!(content.contains("already_delivered"), !long || wait);
        assert_eq!(content.contains(&report), long && !wait);

        // Push both the original delivery and review outside the retained tail.
        let capacity = 60_000;
        parent.client.fixture_limits(capacity, Some(4096));
        while parent.locked_estimate()
            < crate::context::threshold(capacity, parent.auto_compact_percent()) + 2_000
        {
            parent.messages.lock().unwrap().push(Value::object([
                ("role", Value::string("assistant")),
                ("content", Value::string("progress ".repeat(400))),
            ]));
        }
        parent.run_turn("Continue", &mut |_| Ok(())).unwrap();
        assert_eq!(parent.context.summary, "Work complete");
        let check = |agent: &Agent| {
            let observer = agent.collaboration();
            let sequence = observer.events_since(0).0;
            let inspect = agent.agent_tool(&action("inspect")).unwrap();
            assert_eq!(inspect.get("closed"), Some(&Value::Bool(true)));
            assert_eq!(inspect.get("reviewed"), Some(&Value::Bool(true)));
            assert_eq!(
                inspect.get("report").unwrap().get("text"),
                Some(&Value::string(&report))
            );
            assert!(observer.snapshot().is_empty());
            assert!(observer.events_since(sequence).1.is_empty());
            assert!(agent.agent_tool(&action("wait")).is_err());
            assert!(agent.agent_tool(&action("diff")).is_err());
            assert!(
                !Value::Array(agent.transport_request().messages)
                    .encode()
                    .contains(MARKER)
            );
        };
        check(&parent);
        let id = parent.sessions().unwrap().id();
        parent.save_session().unwrap();
        drop(parent);
        let mut resumed = new_parent();
        resumed.resume(&id).unwrap();
        check(&resumed);
        assert_eq!(fixture.finish().len(), 5 + usize::from(wait));
    }
}

type Stamps = (String, bool, Option<bool>, Option<bool>);

/// A receipt's kind, whether it came from an agent call and whether a turn and a
/// call of the main agent ran.
fn stamps(receipt: &Value) -> Stamps {
    let flag = |key| match receipt.get(key) {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => None,
    };
    (
        receipt
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        flag("agent_call").unwrap_or(false),
        flag("in_turn"),
        flag("in_call"),
    )
}

#[test]
fn receipts_record_the_call_that_wrote_them_and_whether_a_turn_ran() {
    let project = Directory::new();
    let home = Directory::new();
    let review = Value::object([
        ("action", Value::string("review")),
        ("id", Value::string("a1")),
        ("report_version", Value::number(1)),
        ("note", Value::string("Checked the report")),
    ]);
    let fixture = HttpFixture::new(vec![
        (200, completion("Child report", vec![])),
        (
            200,
            completion("", vec![tool_call("review-1", "agent", review)]),
        ),
        (200, completion("Reviewed", vec![])),
    ]);
    let mut parent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    parent.enable_sessions(home.path()).unwrap();
    let create = super::tests::create();
    parent.agent_tool(&create).unwrap();
    let observer = parent.collaboration();
    observer
        .wait(Some("a1"), Duration::from_secs(5), &Cancellation::default())
        .unwrap();
    parent
        .run_turn(
            crate::attachments::Prompt::plain("Review the report"),
            &mut |_| Ok(()),
        )
        .unwrap();
    parent
        .agent_tool(&Value::object([
            ("action", Value::string("close")),
            ("id", Value::string("a1")),
        ]))
        .unwrap();
    let expected: [Stamps; 5] = [
        ("created", true, false, false),
        // The child's own receipts belong to no call.
        ("received", false, false, false),
        ("returned", false, false, false),
        ("reviewed", true, true, true),
        ("closed", true, false, false),
    ]
    .map(|(kind, agent_call, in_turn, in_call)| {
        (kind.into(), agent_call, Some(in_turn), Some(in_call))
    });
    let receipts = observer.events_since(0).1;
    assert_eq!(receipts.iter().map(stamps).collect::<Vec<_>>(), expected);
    let saved = parent.sessions().unwrap().snapshot().events;
    let saved = saved
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("collaboration"))
        .map(stamps)
        .collect::<Vec<_>>();
    assert_eq!(saved, expected);
    assert_eq!(fixture.finish().len(), 3);
}
