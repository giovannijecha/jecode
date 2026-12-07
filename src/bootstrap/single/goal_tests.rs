use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    json,
    test_support::{Directory, HttpFixture, completion, request_messages, tool_call},
    tools::Tools,
};

fn agent(home: &Directory, project: &Directory, fixture: &HttpFixture) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn action(id: &str, action: &str, key: &str, text: &str) -> Value {
    completion(
        "",
        vec![tool_call(
            id,
            "goal",
            Value::object([
                ("action", Value::string(action)),
                (key, Value::string(text)),
            ]),
        )],
    )
}

fn run_json(
    agent: &mut Agent,
    prompt: Prompt,
    start: Option<&GoalStart>,
) -> (Result<(), String>, Value) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = run(agent, prompt, start, true, &mut stdout, &mut stderr);
    assert!(stderr.is_empty());
    let stdout = String::from_utf8(stdout).unwrap();
    let rows = stdout
        .lines()
        .map(|line| json::parse(line).unwrap())
        .collect::<Vec<_>>();
    let final_row = rows.last().unwrap().clone();
    assert_eq!(
        final_row.get("type").and_then(Value::as_str),
        Some("result")
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.get("type") == Some(&Value::string("result")))
            .count(),
        1
    );
    (result, final_row)
}

fn assert_outcomes(result: &Value, run_status: &str, goal_status: &str) {
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some(run_status)
    );
    let goal = result.get("goal").expect("Goal outcome is independent");
    assert_eq!(
        goal.get("status").and_then(Value::as_str),
        Some(goal_status)
    );
}

#[test]
fn goal_only_runs_automatically_and_keeps_a_redacted_result_after_the_last_turn() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            action("next", "continue", "reason", "Verify a second sample"),
        ),
        (
            200,
            action(
                "done",
                "completed",
                "reason",
                "Samples matched; fixture-secret",
            ),
        ),
    ]);
    let mut agent = agent(&home, &project, &fixture);
    agent.include_credentials(crate::redact::Redactor::new("fixture-secret".into()));
    let (result, row) = run_json(
        &mut agent,
        Prompt::default(),
        Some(&GoalStart::Create("Verify the export schema".into())),
    );
    result.unwrap();
    assert_outcomes(&row, "completed", "completed");
    assert!(!row.encode().contains("fixture-secret"));
    assert!(row.encode().contains("Samples matched; [redacted]"));
    assert_eq!(
        row.get("goal")
            .unwrap()
            .get("turns")
            .and_then(Value::as_usize),
        Some(2)
    );
    for request in fixture.finish() {
        assert!(request.body.encode().contains("Verify the export schema"));
        assert!(
            request_messages(&request.body)
                .iter()
                .all(|message| message.get("role").and_then(Value::as_str) != Some("user"))
        );
    }
}

#[test]
fn headless_treats_guidance_and_piped_data_as_one_initial_message_and_never_confirms() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            action("replace", "propose", "objective", "Unconfirmed objective"),
        ),
        (
            200,
            action("blocked", "blocked", "reason", "Input schema missing"),
        ),
    ]);
    let mut agent = agent(&home, &project, &fixture);
    let guidance = crate::bootstrap::input::compose_goal(
        Some("Verify legacy first".into()),
        Some("example;123\n".into()),
    );
    let (result, row) = run_json(
        &mut agent,
        Prompt::plain(guidance),
        Some(&GoalStart::Create("Verify exports".into())),
    );
    assert!(result.unwrap_err().contains("blocked"));
    assert_outcomes(&row, "completed", "blocked");
    let objective = row
        .get("goal")
        .unwrap()
        .get("objective")
        .and_then(Value::as_str);
    assert_eq!(objective, Some("Verify exports"));
    let requests = fixture.finish();
    assert!(
        requests[1]
            .body
            .encode()
            .contains("No interactive confirmation is available")
    );
    for request in requests {
        let history = request_messages(&request.body);
        let users = history
            .iter()
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
            .collect::<Vec<_>>();
        assert_eq!(users.len(), 1);
        assert_eq!(
            users[0].get("content").and_then(Value::as_str),
            Some("Verify legacy first\n\n<stdin>\nexample;123\n</stdin>")
        );
    }
}

#[test]
fn a_model_created_goal_is_a_goal_run_but_an_ordinary_saved_goal_turn_is_not() {
    for (action_name, status) in [("pause", "paused"), ("blocked", "blocked")] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![
            (
                200,
                action("create", "create", "objective", "Verify exports"),
            ),
            (
                200,
                action("next", "continue", "reason", "Review more cases"),
            ),
            (
                200,
                action("stop", action_name, "reason", "Input unavailable"),
            ),
            (200, completion("Normal answer", vec![])),
            (
                200,
                action("done", "completed", "reason", "Verified the schema"),
            ),
        ]);
        let mut first = agent(&home, &project, &fixture);
        let (result, row) = run_json(
            &mut first,
            Prompt::plain("Start a Goal to verify exports"),
            None,
        );
        assert!(result.unwrap_err().contains(status));
        assert_outcomes(&row, "completed", status);
        let id = first.sessions().unwrap().id();
        drop(first);

        let mut reopened = agent(&home, &project, &fixture);
        reopened.resume(&id).unwrap();
        let (result, ordinary) = run_json(&mut reopened, Prompt::plain("Give me a summary"), None);
        result.unwrap();
        assert_outcomes(&ordinary, "completed", status);
        assert_eq!(ordinary.get("goal"), row.get("goal"));

        let (result, resumed) =
            run_json(&mut reopened, Prompt::default(), Some(&GoalStart::Resume));
        result.unwrap();
        assert_outcomes(&resumed, "completed", "completed");
        let (result, completed) =
            run_json(&mut reopened, Prompt::default(), Some(&GoalStart::Resume));
        assert!(result.unwrap_err().contains("complete"));
        assert_outcomes(&completed, "failed", "completed");
        assert_eq!(fixture.finish().len(), 5);
    }
}
