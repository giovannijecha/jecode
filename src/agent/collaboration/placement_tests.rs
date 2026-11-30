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
        for (position, text) in first.states {
            parent.context.anchor_state(position, text);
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
        for (position, text) in before.states {
            parent.context.anchor_state(position, text);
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

type Stamps = (String, Option<String>, Option<bool>, Option<bool>);

/// A receipt's kind, the work label it records and whether a turn and a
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
        receipt.get("work").and_then(Value::as_str).map(Into::into),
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
        ("work", Value::string("Review the search work")),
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
    let mut create = super::tests::create();
    if let Value::Object(fields) = &mut create {
        fields.insert("work".into(), Value::string("Split the search work"));
    }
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
        ("created", Some("Split the search work"), false, false),
        // The child's own receipts belong to no call.
        ("received", None, false, false),
        ("returned", None, false, false),
        ("reviewed", Some("Review the search work"), true, true),
        // A call without a work label records an empty one.
        ("closed", Some(""), false, false),
    ]
    .map(|(kind, work, in_turn, in_call)| {
        (
            kind.into(),
            work.map(Into::into),
            Some(in_turn),
            Some(in_call),
        )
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
