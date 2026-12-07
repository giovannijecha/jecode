use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    goal::Status,
    json::Value,
    test_support::{Directory, HttpFixture, completion, request_messages, tool_call},
    tools::Tools,
};
use std::io::{Cursor, Read};

fn frontend(home: &Directory, project: &Directory, endpoint: &str) -> (Agent, SessionConfig) {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    let config = SessionConfig {
        store: Store::new(home.path().to_path_buf()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    };
    (agent, config)
}

fn action(id: &str, action: &str, fields: &[(&str, &str)]) -> Value {
    let mut arguments = vec![("action", Value::string(action))];
    arguments.extend(
        fields
            .iter()
            .map(|(key, value)| (*key, Value::string(*value))),
    );
    completion("", vec![tool_call(id, "goal", Value::entries(arguments))])
}

#[test]
fn plain_goal_controls_preserve_the_saved_draft_and_conversation() {
    let home = Directory::new();
    let project = Directory::new();
    let (mut agent, mut config) = frontend(&home, &project, "http://127.0.0.1:1/chat/completions");
    let goals = agent.goals();
    goals.create("Verify existing exports").unwrap();
    goals.pause("Waiting on test data").unwrap();
    let session = agent.sessions().unwrap();
    let mut input = session.snapshot().input;
    input.draft = crate::sessions::Draft::from_prompt(Prompt::plain("Keep this draft"));
    let draft = input.draft.clone();
    session.input(input);
    session.flush().unwrap();

    let mut output = Vec::new();
    let mut status = Vec::new();
    chat(
        &mut agent,
        &mut config,
        &mut Cursor::new("/goal\n/goal Do not replace\n2\n/goal Verify new exports\n\n1\n/goal\n/goal clear\n/goal\n/exit\n"),
        &mut output,
        &mut status,
        Vec::new(),
    ).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("Waiting on test data"));
    assert!(text.contains("Current Goal kept."));
    assert!(text.contains("No choice made."));
    assert!(text.contains("Goal replaced · stays paused"));
    assert!(text.contains("Objective:\n    Verify new exports"));
    assert!(text.contains("No Goal in this conversation."));
    assert_eq!(agent.sessions().unwrap().id(), session.id());
    assert_eq!(session.snapshot().input.draft, draft);
    assert!(goals.current().is_none());
    assert!(status.is_empty());
}

#[test]
fn plain_model_proposal_is_inline_and_eof_never_converts_to_consent() {
    for (response, outcome, objective) in [
        ("1\n", "replaced", "Check both export formats"),
        ("2\n", "declined", "Check CSV exports"),
        ("1", "closed", "Check CSV exports"),
    ] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![
            (
                200,
                action(
                    "proposal",
                    "propose",
                    &[
                        ("objective", "Check both export formats"),
                        ("reason", "JSON uses the same schema"),
                    ],
                ),
            ),
            (
                200,
                action("done", "completed", &[("reason", "Verified export schema")]),
            ),
        ]);
        let (mut agent, mut config) = frontend(&home, &project, &fixture.endpoint);
        let mut output = Vec::new();
        chat(
            &mut agent,
            &mut config,
            &mut Cursor::new(format!("/goal Check CSV exports\n{response}")),
            &mut output,
            &mut Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Replace Goal · from the model"));
        assert!(text.contains("Current:\n    Check CSV exports"));
        assert!(text.contains("Proposed:\n    Check both export formats"));
        assert!(text.contains("JSON uses the same schema"));
        let goal = agent.goals().current().unwrap();
        assert_eq!(goal.status, Status::Completed);
        assert_eq!(goal.objective, objective);
        let requests = fixture.finish();
        assert!(requests[1].body.encode().contains(outcome));
        for request in requests {
            assert!(
                request_messages(&request.body)
                    .iter()
                    .all(|message| message.get("role").and_then(Value::as_str) != Some("user"))
            );
        }
    }
}

/// The cooked line arrives as soon as the first automatic turn starts.
struct BoundaryInput {
    blocking: Cursor<&'static str>,
    reading: bool,
    ready: Option<String>,
}

impl ChatInput for BoundaryInput {
    fn prefetch(&mut self) -> Result<(), String> {
        self.reading = true;
        Ok(())
    }

    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        Ok(
            if self.reading
                && let Some(line) = self.ready.take()
            {
                Poll::Ready(Some(line))
            } else {
                Poll::Pending
            },
        )
    }
}

impl Read for BoundaryInput {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        self.blocking.read(output)
    }
}

impl BufRead for BoundaryInput {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.blocking.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.blocking.consume(amount);
    }
}

#[test]
fn plain_goal_prioritizes_a_submitted_pause_before_the_next_request() {
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![
        (
            200,
            action("next", "continue", &[("reason", "More work remains")]),
        ),
        (
            200,
            action("done", "completed", &[("reason", "Verified export schema")]),
        ),
    ]);
    let (mut agent, mut config) = frontend(&home, &project, &fixture.endpoint);
    let mut input = BoundaryInput {
        blocking: Cursor::new("/goal Verify the export\n/goal\n/goal resume\n/exit\n"),
        reading: false,
        ready: Some("/goal pause\n".into()),
    };
    let mut output = Vec::new();
    chat_inner(
        &mut agent,
        &mut config,
        &mut input,
        &mut output,
        &mut Vec::new(),
        Vec::new(),
        ChatStart::default(),
    )
    .unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("Goal paused · /goal resume continues"));
    assert!(text.contains("Goal · Paused · turns: 1"));
    assert!(text.contains("Reason:\n    by you"));
    assert!(text.contains("Goal resumed."));
    let goal = agent.goals().current().unwrap();
    assert_eq!((goal.status, goal.turns), (Status::Completed, 2));
    assert_eq!(fixture.finish().len(), 2);
}
