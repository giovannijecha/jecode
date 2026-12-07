use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    effort::Effort,
    test_support::{Directory, HttpFixture, completion, request_messages, tool_call},
    tools::Tools,
};

fn agent(home: &Directory, project: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    agent
}

fn report(id: &str, action: &str, note: &str) -> Value {
    completion(
        "Working toward the objective",
        vec![tool_call(
            id,
            "goal",
            Value::object([
                ("action", Value::string(action)),
                ("reason", Value::string(note)),
            ]),
        )],
    )
}

fn objective(id: &str, action: &str, text: &str) -> Value {
    completion(
        "",
        vec![tool_call(
            id,
            "goal",
            Value::object([
                ("action", Value::string(action)),
                ("objective", Value::string(text)),
            ]),
        )],
    )
}

#[test]
fn goal_runs_two_checkpointed_turns_without_new_input_or_a_synthetic_prompt() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, report("next", "continue", "Run the importer tests")),
        (200, report("done", "completed", "Importer tests exit 0")),
    ]);
    let mut agent = agent(&home, &project, &fixture.endpoint);
    agent
        .goals()
        .create("Keep the importer tests green")
        .unwrap();
    assert!(agent.continue_goal(&mut |_| Ok(())).unwrap());
    assert_eq!(agent.sessions().unwrap().snapshot().goal.unwrap().turns, 1);
    assert!(agent.can_continue_goal());
    assert!(agent.continue_goal(&mut |_| Ok(())).unwrap());
    let saved = agent.sessions().unwrap().snapshot().goal.unwrap();
    assert_eq!(saved.status, Status::Completed);
    assert_eq!(saved.turns, 2);
    assert_eq!(saved.detail.as_deref(), Some("Importer tests exit 0"));
    assert!(!agent.continue_goal(&mut |_| Ok(())).unwrap());
    assert!(agent.goals().resume().is_err());
    let requests = fixture.finish();
    for request in &requests {
        assert!(
            request
                .body
                .encode()
                .contains("Keep the importer tests green")
        );
        assert!(
            !request_messages(&request.body)
                .iter()
                .any(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        );
    }
    assert!(requests[1].body.encode().contains("Run the importer tests"));
}

#[test]
fn goal_turns_reuse_the_delivered_state_until_the_status_changes() {
    for objective in [
        "Keep the codec tests green",
        "Document the heading ‘Processes that finished, each shown once:’",
    ] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![
            (200, report("one", "continue", "Run the parser tests")),
            (200, report("two", "continue", "Run the writer tests")),
            (200, report("three", "completed", "Both suites exit 0")),
        ]);
        let mut agent = agent(&home, &project, &fixture.endpoint);
        agent.goals().create(objective).unwrap();
        while agent.continue_goal(&mut |_| Ok(())).unwrap() {}
        assert_eq!(agent.goals().current().unwrap().turns, 3);
        let requests = fixture.finish();
        let states = requests[2]
            .body
            .encode()
            .matches("Current conversation goal:")
            .count();
        // Neither progress counters nor a heading quoted inside the goal
        // should add another copy of the full session state.
        assert_eq!(states, 1, "{objective}");
    }
}

#[test]
fn goal_no_report_pauses_and_an_ordinary_message_does_not_resume_it() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("First answer", vec![])),
        (200, completion("Ordinary answer", vec![])),
        (200, completion("Fresh answer", vec![])),
    ]);
    let mut agent = agent(&home, &project, &fixture.endpoint);
    agent.goals().create("Verify outputs").unwrap();
    agent.continue_goal(&mut |_| Ok(())).unwrap();
    assert!(!agent.continue_goal(&mut |_| Ok(())).unwrap());
    let goal = agent.goals().current().unwrap();
    assert_eq!(goal.status, Status::Paused);
    assert_eq!(goal.detail.as_deref(), Some("No next step requested"));
    agent
        .run_turn("Explain what you did", &mut |_| Ok(()))
        .unwrap();
    assert_eq!(agent.goals().current(), Some(goal));
    assert!(!agent.can_continue_goal());
    agent
        .start_new("fixture/model".into(), Effort::Default)
        .unwrap();
    assert_eq!(agent.goals().current(), None);
    agent.run_turn("Ordinary work", &mut |_| Ok(())).unwrap();
    assert!(!agent.can_continue_goal());
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn goal_stop_wins_over_a_continue_receipt_and_does_not_issue_another_request() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(
        200,
        report("next", "continue", "An unfinished test"),
    )]);
    let mut agent = agent(&home, &project, &fixture.endpoint);
    agent.goals().create("Keep working").unwrap();
    let cancel = agent.cancellation();
    let _ = agent.continue_goal(&mut |event| {
        if matches!(event, Event::ToolFinished { .. }) {
            cancel.cancel();
        }
        Ok(())
    });
    assert_eq!(agent.goals().current().unwrap().status, Status::Paused);
    assert!(!agent.continue_goal(&mut |_| Ok(())).unwrap());
    assert!(!agent.can_continue_collaboration());
    assert!(!agent.can_continue_processes());
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn cancelled_goal_turn_does_not_pause_an_explicitly_resumed_revision() {
    for proposal in [false, true] {
        let home = Directory::new();
        let project = Directory::new();
        let first = if proposal {
            objective("replace", "propose", "A replacement goal")
        } else {
            report("next", "continue", "Work remains")
        };
        let fixture = HttpFixture::new(vec![
            (200, first),
            (200, report("done", "completed", "Verified after resume")),
        ]);
        let mut agent = agent(&home, &project, &fixture.endpoint);
        let goals = agent.goals();
        goals.create("An original goal").unwrap();
        goals.set_available(true);
        let token = agent.cancellation();
        let mut resumed = None;
        let stopped = agent.continue_goal(&mut |event| {
            match event {
                Event::GoalProposal { proposal } => {
                    goals.answer(&proposal.id, Decision::Replace)?;
                }
                Event::ToolFinished { .. } if !proposal => {}
                _ => return Ok(()),
            }
            // The foreground may pause and resume before the worker collects
            // its stop or its already recorded proposal reply.
            assert!(goals.pause("By you")?);
            token.cancel();
            resumed = Some(goals.resume()?);
            Ok(())
        });
        assert!(stopped.is_err());
        assert_eq!(goals.current(), resumed);
        assert!(agent.can_continue_goal());
        token.reset();
        assert!(agent.continue_goal(&mut |_| Ok(())).unwrap());
        assert_eq!(goals.current().unwrap().status, Status::Completed);
        assert_eq!(fixture.finish().len(), 2);
    }
}

#[test]
fn goal_model_creates_but_an_unavailable_proposal_cannot_replace_it() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            objective("create", "create", "Verify the existing format"),
        ),
        (
            200,
            objective("proposal", "propose", "Remove the existing format"),
        ),
        (
            200,
            report("block", "blocked", "Need approval to change the format"),
        ),
    ]);
    let mut agent = agent(&home, &project, &fixture.endpoint);
    agent
        .run_turn("Start a goal and verify the existing format", &mut |_| {
            Ok(())
        })
        .unwrap();
    let goal = agent.goals().current().unwrap();
    assert_eq!(goal.objective, "Verify the existing format");
    assert_eq!(goal.status, Status::Blocked);
    assert!(!agent.can_continue_goal());
    let requests = fixture.finish();
    assert!(
        requests[2]
            .body
            .encode()
            .contains("No interactive confirmation is available")
    );
}

#[test]
fn goal_proposal_returns_declined_or_replaced_to_the_same_turn() {
    for decision in [Decision::Keep, Decision::Close, Decision::Replace] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![
            (
                200,
                objective("prop", "propose", "A new and verifiable objective"),
            ),
            (200, completion("Explained the decision", vec![])),
        ]);
        let mut agent = agent(&home, &project, &fixture.endpoint);
        let goals = agent.goals();
        goals.create("Original objective").unwrap();
        goals.pause("By you").unwrap();
        goals.set_available(true);
        agent
            .run_turn("Talk about the goal", &mut |event| {
                if let Event::GoalProposal { proposal } = event {
                    assert_eq!(goals.current().unwrap().objective, "Original objective");
                    assert_eq!(proposal.current.status, Status::Paused);
                    assert_eq!(proposal.objective, "A new and verifiable objective");
                    goals.answer(&proposal.id, decision)?;
                }
                Ok(())
            })
            .unwrap();
        let goal = goals.current().unwrap();
        assert_eq!(goal.status, Status::Paused);
        assert!(!agent.can_continue_goal());
        let (expected, outcome) = match decision {
            Decision::Replace => ("A new and verifiable objective", "replaced"),
            Decision::Keep => ("Original objective", "declined"),
            Decision::Close => ("Original objective", "closed"),
        };
        assert_eq!(goal.objective, expected);
        assert!(fixture.finish()[1].body.encode().contains(outcome));
    }
}

#[test]
fn goal_clear_leaves_the_current_turn_but_refuses_a_stale_tool_call() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, report("stale", "continue", "An old next step")),
        (200, completion("Finished without a goal", vec![])),
    ]);
    let mut agent = agent(&home, &project, &fixture.endpoint);
    let goals = agent.goals();
    goals.create("An original objective").unwrap();
    agent.continue_goal(&mut |event| {
        if matches!(event, Event::Message { ref text } if text == "Working toward the objective") {
            assert!(goals.clear()?);
        }
        Ok(())
    }).unwrap();
    assert!(goals.current().is_none());
    assert!(!agent.can_continue_goal());
    let requests = fixture.finish();
    assert!(
        requests[1]
            .body
            .encode()
            .contains("There is no matching active goal")
    );
    assert!(
        requests[1]
            .body
            .encode()
            .contains("Current conversation goal: none.")
    );
}

#[test]
fn goal_reopen_pauses_active_and_explicit_resume_does_not_carry_to_new() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(200, report("finish", "completed", "Verified open"))]);
    let first = agent(&home, &project, &fixture.endpoint);
    first
        .goals()
        .create("A goal saved before the first turn")
        .unwrap();
    let id = first.sessions().unwrap().id();
    drop(first);
    let mut reopened = agent(&home, &project, &fixture.endpoint);
    reopened.resume(&id).unwrap();
    assert!(!reopened.continue_goal(&mut |_| Ok(())).unwrap());
    let saved = reopened.sessions().unwrap().snapshot().goal.unwrap();
    assert_eq!(saved.status, Status::Paused);
    assert_eq!(saved.detail.as_deref(), Some("Session reopened"));
    assert_eq!(saved.objective, "A goal saved before the first turn");
    reopened.goals().resume().unwrap();
    assert!(reopened.continue_goal(&mut |_| Ok(())).unwrap());
    reopened
        .start_new("fixture/model".into(), Effort::Default)
        .unwrap();
    assert_eq!(reopened.goals().current(), None);
    assert!(!reopened.can_continue_goal());
    assert_eq!(fixture.finish().len(), 1);
}
