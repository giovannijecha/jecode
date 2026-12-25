use super::*;

#[test]
fn recording_a_call_and_continuing_a_sequence_are_separate_decisions() {
    // Standalone is_error, stop sequence, combined is_error.
    const CONTINUE: (bool, bool, bool) = (false, false, false);
    const END_WAIT: (bool, bool, bool) = (false, true, false);
    const OPERATION_FAILED: (bool, bool, bool) = (false, true, true);
    const CALL_FAILED: (bool, bool, bool) = (true, true, true);

    for (tool, raw, expected) in [
        ("read", r#"{"truncated":true}"#, CONTINUE),
        ("read", r#"{"error":"missing"}"#, CALL_FAILED),
        (
            "edit",
            r#"{"files":[{}, {"error":"missing"}]}"#,
            CALL_FAILED,
        ),
        ("write", r#"{"outcome":"completed"}"#, CONTINUE),
        ("write", r#"{"outcome":"unknown"}"#, OPERATION_FAILED),
        (
            "write",
            r#"{"outcome":"unavailable","error":"refused"}"#,
            CALL_FAILED,
        ),
        ("bash", r#"{"exit_code":0,"timed_out":false}"#, CONTINUE),
        ("bash", r#"{"exit_code":1}"#, CALL_FAILED),
        ("exec", r#"{"exit_code":null}"#, CALL_FAILED),
        (
            "exec",
            r#"{"status":"exited","exit_code":null}"#,
            CALL_FAILED,
        ),
        (
            "exec",
            r#"{"exit_code":null,"cancelled":true}"#,
            CALL_FAILED,
        ),
        ("exec", r#"{"timed_out":true}"#, CALL_FAILED),
        ("bash", r#"{"status":"stopped"}"#, CALL_FAILED),
        ("exec", r#"{"status":"stopped"}"#, CALL_FAILED),
        ("process", r#"{"status":"stopped"}"#, CONTINUE),
        ("process", r#"{"status":"running"}"#, CONTINUE),
        ("process", r#"{"status":"exited","exit_code":0}"#, CONTINUE),
        (
            "process",
            r#"{"status":"exited","exit_code":1}"#,
            OPERATION_FAILED,
        ),
        (
            "process",
            r#"{"status":"exited","exit_code":null}"#,
            OPERATION_FAILED,
        ),
        (
            "process",
            r#"{"outcome":"unknown","error":"lost"}"#,
            CALL_FAILED,
        ),
        (
            "process",
            r#"{"status":"running","moved_to_background":true}"#,
            END_WAIT,
        ),
        (
            "process",
            r#"{"status":"timed_out","moved_to_background":true}"#,
            OPERATION_FAILED,
        ),
        ("bash", r#"{"status":"running","yielded":true}"#, END_WAIT),
        ("exec", r#"{"status":"running"}"#, CONTINUE),
    ] {
        let result = json::parse(raw).unwrap();
        let call = ToolCall {
            id: "s1".into(),
            name: tool.into(),
            arguments: "{}".into(),
        };
        let sequence = combined(&[call], vec![(tool.into(), result.clone())]);
        let actual = (
            outcome::is_error(tool, &result),
            outcome::blocks_sequence(tool, &result),
            outcome::is_error("steps", &sequence),
        );
        assert_eq!(actual, expected, "{tool}: {raw}");
    }
}

#[test]
fn only_executed_steps_contribute_failures() {
    let mut batch = json::parse(
        r#"{"steps":[
        {"tool":"read","result":{"content":"ok"}},
        {"tool":"bash","result":{"status":"running","yielded":true}},
        {"tool":"write","outcome":"not_run"}
    ]}"#,
    )
    .unwrap();
    assert!(!outcome::is_error("steps", &batch));
    if let Value::Object(fields) = &mut batch {
        fields.insert("error".into(), Value::string("refused"));
    }
    assert!(outcome::is_error("steps", &batch));
}
