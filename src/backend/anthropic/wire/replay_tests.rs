use super::*;

#[test]
fn native_replay_keeps_received_tool_input_while_canonical_call_holds_executed_arguments() {
    let original = r#"{"exclude":"[\"a.rs\",\"b.rs\"]"}"#;
    let decoded = crate::tools::coerce::arguments("list", original).unwrap();
    let thinking = Value::object([
        ("type", Value::string("thinking")),
        ("thinking", Value::string("List all but two files")),
        ("signature", Value::string("fixture-signature")),
    ]);
    let tool = Value::object([
        ("type", Value::string("tool_use")),
        ("id", Value::string("list-1")),
        ("name", Value::string("list")),
        ("input", crate::json::parse(original).unwrap()),
        ("provider_extension", Value::Bool(true)),
    ]);
    let later = Value::object([
        ("type", Value::string("redacted_thinking")),
        ("data", Value::string("fixture-redacted")),
    ]);
    let native = vec![thinking, tool, later];
    let mut message = Value::object([
        ("role", Value::string("assistant")),
        (
            "tool_calls",
            Value::Array(vec![
                ToolCall {
                    id: "list-1".into(),
                    name: "list".into(),
                    arguments: decoded.clone(),
                }
                .value(),
            ]),
        ),
        ("anthropic_blocks", Value::Array(native.clone())),
    ]);
    let origin = crate::conversation::Origin::with_account("anthropic", "model", None);
    crate::conversation::stamp(&mut message, &origin);
    let projected = crate::conversation::project(&message, &origin);
    let replayed = assistant(&projected).unwrap();
    assert_eq!(replayed.get("content"), Some(&Value::Array(native)));
    let canonical = ToolCall::parse(&projected.get("tool_calls").unwrap().as_array().unwrap()[0]);
    assert_eq!(canonical.unwrap().arguments, decoded);
}

#[test]
fn portable_replay_preserves_rejected_arguments_in_an_object() {
    for raw in ["{", "[]", "null"] {
        let call = ToolCall {
            id: "bad".into(),
            name: "write".into(),
            arguments: raw.into(),
        };
        let message = Value::object([("tool_calls", Value::Array(vec![call.value()]))]);
        let replay = assistant(&message).unwrap();
        let block = &replay.get("content").unwrap().as_array().unwrap()[0];
        assert_eq!(block.get("id"), Some(&Value::string("bad")));
        assert_eq!(
            block.get("input").unwrap().get("invalid_arguments"),
            Some(&Value::string(raw))
        );
    }
}

#[test]
fn replay_of_an_unmarked_tool_failure_keeps_its_wire_shape() {
    let messages = crate::json::parse(
        r#"[
            {"role":"assistant","content":"","tool_calls":[{"id":"legacy","name":"bash","arguments":"{}"}]},
            {"role":"tool","tool_call_id":"legacy","content":"{\"exit_code\":7}"}
        ]"#,
    )
    .unwrap();
    let body = request(
        "claude-opus-5-5",
        Effort::High,
        messages.as_array().unwrap(),
        None,
        None,
        Some("adaptive"),
        None,
    )
    .unwrap();
    let result = &body.get("messages").unwrap().as_array().unwrap()[1]
        .get("content")
        .unwrap()
        .as_array()
        .unwrap()[0];
    assert_eq!(
        result,
        &Value::object([
            ("cache_control", ephemeral()),
            ("type", Value::string("tool_result")),
            ("tool_use_id", Value::string("legacy")),
            ("content", Value::string(r#"{"exit_code":7}"#)),
        ])
    );
}
