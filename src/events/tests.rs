use super::*;

#[test]
fn local_web_and_browser_cards_show_actions_and_artifacts() {
    let fetch = Value::object([
        ("action", Value::string("fetch")),
        ("url", Value::string("https://example.org/")),
    ]);
    assert_eq!(target("web", &fetch), "fetch https://example.org/");
    let fetched = Value::object([("status", Value::number(200)), ("bytes", Value::number(42))]);
    assert_eq!(tool_summary("web", &fetched), "HTTP 200 · 42 bytes");

    let screenshot = Value::object([
        ("action", Value::string("screenshot")),
        ("tab_id", Value::string("tab-1")),
    ]);
    assert_eq!(target("browser", &screenshot), "screenshot tab-1");
    // Typed text can be a password: like fill, type names only its target.
    let typed = Value::object([
        ("action", Value::string("type")),
        ("selector", Value::string("#editor")),
        ("text", Value::string("secret")),
        ("tab_id", Value::string("tab-1")),
    ]);
    assert_eq!(target("browser", &typed), "type #editor");
    let captured = Value::object([("screenshot_path", Value::string("tmp:browser/shot.png"))]);
    assert_eq!(
        tool_summary("browser", &captured),
        "screenshot saved to tmp:browser/shot.png"
    );
    let crawl = Value::object([
        ("pages_in_call", Value::number(35)),
        ("pages_truncated", Value::Bool(true)),
        ("manifest_repaired", Value::Bool(true)),
        ("queued", Value::number(4)),
        (
            "pages",
            Value::Array(vec![Value::object([("error", Value::string("offline"))])]),
        ),
    ]);
    assert_eq!(
        tool_summary("web", &crawl),
        "crawled 35 pages; 1 failed in preview; 4 queued; manifest repaired"
    );
}

#[test]
fn a_restored_root_notice_keeps_the_root_code() {
    let notice = crate::json::parse(
        r#"{"process_id":"process-1","status":"running","root_process":{"pid":40,"status":"exited","exit_code":7,"exited_after_ms":85},"descendants":{"running":2}}"#,
    )
    .unwrap();
    assert_eq!(
        super::tool_summary("process", &notice),
        "root exited with code 7; tree running · process-1"
    );
    let without = crate::json::parse(
        r#"{"process_id":"process-1","status":"running","root_process":{"pid":40,"status":"exited","exit_code":null}}"#,
    )
    .unwrap();
    assert_eq!(
        super::tool_summary("process", &without),
        "root exited without an exit code; tree running · process-1"
    );
}

#[test]
fn write_and_edit_summaries_reflect_unified_status_fields() {
    assert_eq!(
        tool_summary(
            "write",
            &Value::object([
                ("status", Value::string("created")),
                ("bytes", Value::number(12)),
            ])
        ),
        "created 12 bytes"
    );
    assert_eq!(
        tool_summary(
            "write",
            &Value::object([
                ("status", Value::string("replaced")),
                ("bytes", Value::number(8)),
            ])
        ),
        "replaced 8 bytes"
    );
    assert_eq!(
        tool_summary(
            "write",
            &Value::object([
                ("status", Value::string("unchanged")),
                ("bytes", Value::number(8)),
            ])
        ),
        "unchanged"
    );
    assert_eq!(
        tool_summary(
            "edit",
            &Value::object([
                ("status", Value::string("edited")),
                ("applied", Value::number(2)),
            ])
        ),
        "edited · 2 replacements"
    );
    assert_eq!(
        tool_summary(
            "edit",
            &Value::object([
                ("status", Value::string("unchanged")),
                ("applied", Value::number(0)),
            ])
        ),
        "unchanged"
    );
}

#[test]
fn a_call_that_never_ran_says_why_instead_of_how_it_finished() {
    for (outcome, says) in [
        ("denied", "Denied · nothing ran; the agent was told"),
        ("unavailable", "Nothing ran"),
    ] {
        let result = Value::object([
            ("outcome", Value::string(outcome)),
            ("reason", Value::string("Nothing ran")),
        ]);
        for name in ["edit", "read", "write", "execute", "list", "web"] {
            assert_eq!(tool_summary(name, &result), says, "{name}");
        }
    }
    // Each still reports through its own route.
    let interrupted = Value::object([
        ("outcome", Value::string("not_executed")),
        ("error", Value::string("Tool was not executed")),
    ]);
    assert_eq!(
        tool_summary("edit", &interrupted),
        "error: Tool was not executed"
    );
}

#[test]
fn an_emptied_file_reports_edited_and_a_no_op_reports_unchanged() {
    use crate::{cancel::Cancellation, mode::Mode};
    let root = crate::test_support::Directory::new();
    std::fs::write(root.path().join("emptied.rs"), "all\n").unwrap();
    std::fs::write(root.path().join("same.rs"), "same\n").unwrap();
    let tools = crate::tools::Tools::new(root.path()).unwrap();
    let run = |path: &str, old: &str, new: &str| {
        let arguments = Value::object([
            ("path", Value::string(path)),
            (
                "edits",
                Value::Array(vec![Value::object([
                    ("old_text", Value::string(old)),
                    ("new_text", Value::string(new)),
                ])]),
            ),
        ])
        .encode();
        tools
            .execute_in(Mode::Full, "edit", &arguments, &Cancellation::default())
            .result
    };
    let result = run("emptied.rs", "all\n", "");
    assert_eq!(
        std::fs::read_to_string(root.path().join("emptied.rs")).unwrap(),
        ""
    );
    assert_eq!(result.get("status"), Some(&Value::string("edited")));
    assert_eq!(result.get("applied"), Some(&Value::number(1)));
    assert_eq!(
        tool_summary("edit", &result),
        "edited · 1 replacement",
        "{result:?}"
    );
    let result = run("same.rs", "same", "same");
    assert_eq!(result.get("status"), Some(&Value::string("unchanged")));
    assert_eq!(result.get("applied"), Some(&Value::number(0)));
    assert_eq!(tool_summary("edit", &result), "unchanged");
}

#[test]
fn routine_targets_ignore_unrelated_arguments() {
    for (name, key, command, fallback) in [
        (
            "read",
            "path",
            "src/lib.rs",
            "src/lib.rs (from line 1, up to 200 lines)",
        ),
        ("execute", "executable", "cargo", "cargo"),
        ("process", "action", "list", "list"),
        ("web", "action", "fetch", "fetch"),
        ("browser", "action", "tabs", "tabs"),
    ] {
        let arguments = Value::object([
            (key, Value::string(command)),
            ("description", Value::string("Inspect relevant results")),
        ]);
        assert_eq!(target(name, &arguments), fallback, "{name}");
    }
}

#[test]
fn agent_target_uses_shown_number_and_keeps_unknown_ids_honest() {
    let shown = Value::object([
        ("action", Value::string("wait")),
        ("id", Value::string("a3")),
        ("display_number", Value::number(1)),
    ]);
    assert_eq!(target("agent", &shown), "wait AGENT 1");
    let unknown = Value::object([
        ("action", Value::string("inspect")),
        ("id", Value::string("a3")),
    ]);
    assert_eq!(target("agent", &unknown), "inspect a3");
}

#[test]
fn execute_summary_uses_unified_observation_contract() {
    let done = Value::object([
        ("process_id", Value::string("process-fixture")),
        ("status", Value::string("completed")),
        ("root_exit_code", Value::number(3)),
        (
            "stdout",
            Value::object([
                ("reference", Value::string("output:fixture:stdout")),
                ("omitted_bytes", Value::number(128)),
            ]),
        ),
    ]);
    assert_eq!(tool_summary("execute", &done), "exit 3; full output saved");
    let background = Value::object([
        ("process_id", Value::string("process-fixture")),
        ("status", Value::string("running")),
    ]);
    assert_eq!(
        tool_summary("execute", &background),
        "started in background · process-fixture"
    );
    let arguments = Value::object([
        ("executable", Value::string("cargo")),
        (
            "args",
            Value::Array(vec![Value::string("test"), Value::string("a b")]),
        ),
    ]);
    assert_eq!(target("execute", &arguments), "cargo [\"test\",\"a b\"]");
}
