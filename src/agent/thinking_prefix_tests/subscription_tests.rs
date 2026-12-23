//! The Claude-plan route maps eligible state to mid-conversation system turns.
//! Continuations must keep valid roles and a stable prefix through resume.

use super::*;
use crate::auth::anthropic::Session;

const MODEL: &str = "claude-opus-5-5";

fn catalog() -> Response {
    let Response::Json(status, mut value) = super::catalog() else {
        unreachable!()
    };
    let Value::Object(fields) = &mut value else {
        unreachable!()
    };
    let Some(Value::Array(models)) = fields.get_mut("data") else {
        unreachable!()
    };
    let Value::Object(model) = &mut models[0] else {
        unreachable!()
    };
    model.insert("id".into(), Value::string(MODEL));
    model.insert("display_name".into(), Value::string("Claude Opus 5.5"));
    Response::Json(status, value)
}

fn agent(fixture: &HttpFixture, directory: &Directory, home: &Directory) -> Agent {
    let api = crate::backend::anthropic::Api::fixture(
        Session::fixture("fixture-anthropic-token"),
        fixture.endpoint.trim_end_matches("/chat/completions"),
    );
    assert_eq!(Service::id(&api), "anthropic");
    let mut agent = Agent::with_backend(
        api.create(MODEL.into()).unwrap(),
        Tools::new(directory.path()).unwrap(),
    );
    agent.set_effort(crate::effort::Effort::Medium);
    agent.modes().set_default(crate::mode::Mode::Full);
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn assert_system_placement(body: &Value) {
    let messages = messages(body);
    let role = |message: &Value| {
        message
            .get("role")
            .and_then(Value::as_str)
            .unwrap()
            .to_owned()
    };
    for (index, message) in messages.iter().enumerate() {
        if role(message) == "system" {
            assert!(index > 0, "A system message cannot be first");
            assert!(matches!(
                role(&messages[index - 1]).as_str(),
                "user" | "system"
            ));
            if let Some(next) = messages.get(index + 1) {
                assert!(matches!(role(next).as_str(), "assistant" | "system"));
            }
        }
    }
}

#[test]
fn subscription_continuation_keeps_valid_roles_and_signed_prefix_through_resume() {
    let directory = Directory::new();
    let home = Directory::new();
    screenshots(&directory);
    let fixture = HttpFixture::streaming(vec![
        catalog(),
        reply(&[signed("", "sig-1"), text("Initial inspection complete.")]),
        reply(&[signed("", "sig-2"), read("toolu_a", r#"{"path":"a.png"}"#)]),
        reply(&[signed("", "sig-3"), text("Follow-up complete.")]),
    ]);
    let mut initial = agent(&fixture, &directory, &home);
    initial
        .run_turn("Inspect the page", &mut |_| Ok(()))
        .unwrap();
    initial.continue_turn(&mut |_| Ok(())).unwrap();
    let id = initial.sessions().unwrap().id();
    drop(initial);
    let requests = bodies(fixture);
    assert_eq!(requests.len(), 3);
    // Prove this fixture takes the subscription-only mapping branch.
    assert_eq!(
        messages(&requests[0])
            .last()
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("system")
    );
    assert_eq!(
        messages(&requests[1])
            .last()
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("user")
    );
    for pair in requests.windows(2) {
        assert_append_only(&pair[0], &pair[1], "subscription continuation");
    }
    for request in &requests {
        assert_system_placement(request);
    }

    let resumed_fixture = HttpFixture::streaming(vec![
        catalog(),
        reply(&[signed("", "sig-4"), read("toolu_b", r#"{"path":"b.png"}"#)]),
        reply(&[signed("", "sig-5"), text("Resumed follow-up complete.")]),
    ]);
    let mut resumed = agent(&resumed_fixture, &directory, &home);
    resumed.resume(&id).unwrap();
    resumed.continue_turn(&mut |_| Ok(())).unwrap();
    let after = bodies(resumed_fixture);
    assert_eq!(after.len(), 2);
    assert_append_only(requests.last().unwrap(), &after[0], "subscription resume");
    assert_append_only(&after[0], &after[1], "subscription resumed tool result");
    for request in &after {
        assert_system_placement(request);
    }
    assert_eq!(images(&after[1]).len(), 2);
    assert_eq!(reasoning(&after[1]), ["sig-1", "sig-2", "sig-3", "sig-4"]);
}

#[test]
fn subscription_replays_failed_and_yielded_tool_results_through_resume() {
    let directory = Directory::new();
    let home = Directory::new();
    std::fs::create_dir(directory.path().join("existing-folder")).unwrap();
    let tool = |id: &str, name: &str, input: Value| {
        Value::object([
            ("type", Value::string("tool_use")),
            ("id", Value::string(id)),
            ("name", Value::string(name)),
            ("input", input),
        ])
    };
    let wait_for_exit = |command: &str| {
        Value::object([
            ("command", Value::string(command)),
            ("wait_ms", Value::number(10_000)),
        ])
    };
    let bash = |id: &str, command: &str| tool(id, "bash", wait_for_exit(command));
    let bash_step =
        |arguments| Value::object([("tool", Value::string("bash")), ("arguments", arguments)]);
    let write_step = |path: &str| {
        Value::object([
            ("tool", Value::string("write")),
            (
                "arguments",
                Value::object([
                    ("path", Value::string(path)),
                    ("content", Value::string("written")),
                ]),
            ),
        ])
    };
    let steps = |id: &str, entries| {
        tool(
            id,
            "steps",
            Value::object([("steps", Value::Array(entries))]),
        )
    };
    let fixture = HttpFixture::streaming(vec![
        catalog(),
        reply(&[
            signed("", "sig-1"),
            bash("toolu_exit", "exit 7"),
            read("toolu_missing", r#"{"path":"not-there.txt"}"#),
            bash("toolu_ok", "printf ok"),
            steps(
                "toolu_failed_steps",
                vec![write_step("existing-folder"), write_step("skipped.txt")],
            ),
            steps("toolu_ok_steps", vec![write_step("saved.txt")]),
            steps(
                "toolu_failed_command_steps",
                vec![bash_step(wait_for_exit("exit 7"))],
            ),
            steps(
                "toolu_yielded_steps",
                vec![bash_step(Value::object([(
                    "command",
                    Value::string("until test -e release; do sleep 0.02; done"),
                )]))],
            ),
        ]),
        reply(&[signed("", "sig-2"), text("I inspected the results.")]),
    ]);
    let mut initial = agent(&fixture, &directory, &home);
    initial
        .tools
        .set_default_wait(std::time::Duration::from_millis(50));
    initial.run_turn("Run the checks", &mut |_| Ok(())).unwrap();
    let id = initial.sessions().unwrap().id();
    std::fs::write(directory.path().join("release"), "").unwrap();
    drop(initial);
    let requests = bodies(fixture);
    assert_eq!(requests.len(), 2);
    let results: Vec<_> = blocks_of(&requests[1], "tool_result").collect();
    assert_eq!(results.len(), 7);
    for (result, (id, is_error)) in results.iter().zip([
        ("toolu_exit", true),
        ("toolu_missing", true),
        ("toolu_ok", false),
        ("toolu_failed_steps", true),
        ("toolu_ok_steps", false),
        ("toolu_failed_command_steps", true),
        ("toolu_yielded_steps", false),
    ]) {
        assert_eq!(result.get("tool_use_id").and_then(Value::as_str), Some(id));
        assert_eq!(
            result.get("is_error"),
            is_error.then_some(&Value::Bool(true))
        );
    }
    let report = crate::json::parse(results[0].get("content").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(report.get("exit_code"), Some(&Value::number(7)));
    let report = crate::json::parse(results[3].get("content").unwrap().as_str().unwrap()).unwrap();
    let steps = report.get("steps").and_then(Value::as_array).unwrap();
    assert!(steps[0].get("result").unwrap().get("error").is_some());
    assert_eq!(
        steps[1].get("outcome").and_then(Value::as_str),
        Some("not_run")
    );
    assert!(!directory.path().join("skipped.txt").exists());
    assert!(directory.path().join("saved.txt").is_file());
    let first_step = |index: usize| {
        let report =
            crate::json::parse(results[index].get("content").unwrap().as_str().unwrap()).unwrap();
        report.get("steps").unwrap().as_array().unwrap()[0]
            .get("result")
            .unwrap()
            .clone()
    };
    assert_eq!(first_step(5).get("exit_code"), Some(&Value::number(7)));
    let pending = first_step(6);
    assert_eq!(
        pending.get("status").and_then(Value::as_str),
        Some("running")
    );
    assert_eq!(pending.get("yielded"), Some(&Value::Bool(true)));

    let resume_fixture = HttpFixture::streaming(vec![
        catalog(),
        reply(&[signed("", "sig-3"), text("Resumed.")]),
    ]);
    let mut resumed = agent(&resume_fixture, &directory, &home);
    resumed.resume(&id).unwrap();
    resumed.continue_turn(&mut |_| Ok(())).unwrap();
    let replayed = bodies(resume_fixture);
    assert_eq!(replayed.len(), 1);
    assert_append_only(&requests[1], &replayed[0], "tool result flags after resume");
}
