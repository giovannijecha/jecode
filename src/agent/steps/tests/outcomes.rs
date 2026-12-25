use super::*;

// A successful poll can report a failed operation. Ending a wait can stop a
// sequence without making the command or the sequence a provider error.
#[test]
fn recording_a_call_and_continuing_a_sequence_are_separate_decisions() {
    // Tool, result, standalone is_error, stop sequence, combined is_error.
    for (tool, raw, call_error, stop, sequence_error) in [
        ("read", r#"{"truncated":true}"#, false, false, false),
        ("read", r#"{"error":"missing"}"#, true, true, true),
        (
            "edit",
            r#"{"files":[{}, {"error":"missing"}]}"#,
            true,
            true,
            true,
        ),
        ("write", r#"{"outcome":"completed"}"#, false, false, false),
        (
            "write",
            r#"{"outcome":"unavailable","error":"refused"}"#,
            true,
            true,
            true,
        ),
        (
            "bash",
            r#"{"exit_code":0,"timed_out":false}"#,
            false,
            false,
            false,
        ),
        ("bash", r#"{"exit_code":1}"#, true, true, true),
        (
            "exec",
            r#"{"exit_code":null,"cancelled":true}"#,
            true,
            true,
            true,
        ),
        ("exec", r#"{"timed_out":true}"#, true, true, true),
        ("bash", r#"{"status":"stopped"}"#, true, true, true),
        ("exec", r#"{"status":"stopped"}"#, true, true, true),
        ("process", r#"{"status":"stopped"}"#, false, false, false),
        (
            "process",
            r#"{"status":"exited","exit_code":1}"#,
            false,
            true,
            true,
        ),
        (
            "process",
            r#"{"outcome":"unknown","error":"lost"}"#,
            true,
            true,
            true,
        ),
        (
            "process",
            r#"{"status":"running","moved_to_background":true}"#,
            false,
            true,
            false,
        ),
        (
            "process",
            r#"{"status":"timed_out","moved_to_background":true}"#,
            false,
            true,
            true,
        ),
        (
            "bash",
            r#"{"status":"running","yielded":true}"#,
            false,
            true,
            false,
        ),
        ("exec", r#"{"status":"running"}"#, false, false, false),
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
        assert_eq!(actual, (call_error, stop, sequence_error), "{tool}: {raw}");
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
