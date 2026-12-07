use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    goal::Status,
    json::Value,
    test_support::{Directory, HttpFixture, completion, request_messages, tool_call},
    tools::Tools,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Cursor, Read},
    rc::Rc,
};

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

#[test]
fn plain_goal_resume_gives_submitted_input_priority_and_carries_the_open_report() {
    use crate::collaboration::workspace::{Mode, Workspace};
    const REPORT: &str = "Fixture result from the collaborator";
    for pause_ready in [true, false] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![(
            200,
            action("done", "completed", &[("reason", "Report checked")]),
        )]);
        let (original, mut config) = frontend(&home, &project, &fixture.endpoint);
        original.goals().create("Verify the report").unwrap();
        let id = original.sessions().unwrap().id();
        let workspace =
            Workspace::prepare(project.path(), home.path(), "a1", Mode::Shared).unwrap();
        let record = Value::object([
            ("id", Value::string("a1")),
            ("number", Value::number(1)),
            ("title", Value::string("Read the fixture")),
            ("state", Value::string("returned")),
            ("workspace", Value::string("shared")),
            ("workspace_info", workspace.value()),
            ("sent_version", Value::number(1)),
            ("received_version", Value::number(1)),
            ("log", Value::Array(vec![])),
            (
                "report",
                Value::object([
                    ("version", Value::number(1)),
                    ("text", Value::string(REPORT)),
                ]),
            ),
        ]);
        let archive = original.archive();
        let after = archive.messages.lock().unwrap().len();
        archive.events.lock().unwrap().push(Value::object([
            ("type", Value::string("collaboration")),
            ("kind", Value::string("returned")),
            ("id", Value::string("a1")),
            ("sequence", Value::number(1)),
            ("after_message", Value::number(after)),
            ("records", Value::Array(vec![record])),
        ]));
        original.save_session().unwrap();
        drop(original);

        let (mut agent, _) = frontend(&home, &project, &fixture.endpoint);
        let mut input = BoundaryInput {
            blocking: Cursor::new(if pause_ready {
                "/goal\n/goal resume\n/exit\n"
            } else {
                "/exit\n"
            }),
            reading: pause_ready,
            ready: pause_ready.then(|| "/goal pause\n".into()),
        };
        let mut output = Vec::new();
        let mut status = Vec::new();
        chat_inner(
            &mut agent,
            &mut config,
            &mut input,
            &mut output,
            &mut status,
            Vec::new(),
            ChatStart {
                resume: Some(Some(id)),
                resume_goal: true,
                ..ChatStart::default()
            },
        )
        .unwrap();
        if pause_ready {
            let output = String::from_utf8(output).unwrap();
            assert!(output.contains("Goal · Paused · turns: 0"), "{output}");
        } else {
            assert!(
                input.reading,
                "the restored Goal, not a standalone collaboration continuation, owns the turn"
            );
        }
        let goal = agent.goals().current().unwrap();
        assert_eq!((goal.status, goal.turns), (Status::Completed, 1));
        let requests = fixture.finish();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].body.encode().matches(REPORT).count(), 1);
    }
}

#[derive(Clone, Default)]
struct Captured(Rc<RefCell<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum InputLine {
    Raw(&'static str),
    Marked(&'static str),
}

struct InlineInput {
    raw: VecDeque<InputLine>,
    line: Cursor<Vec<u8>>,
    output: Captured,
    queued: Option<VecDeque<String>>,
}

impl ChatInput for InlineInput {
    fn prefetch(&mut self) -> Result<(), String> {
        self.queued.get_or_insert_with(VecDeque::new);
        Ok(())
    }

    fn chat_queue(&mut self) -> Option<&mut VecDeque<String>> {
        self.queued.as_mut()
    }
}

impl Read for InlineInput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let len = self.fill_buf()?.read(buffer)?;
        self.consume(len);
        Ok(len)
    }
}

impl BufRead for InlineInput {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.line.position() == self.line.get_ref().len() as u64 {
            let bytes = match self.raw.pop_front() {
                Some(InputLine::Raw(line)) => line.as_bytes().to_vec(),
                Some(InputLine::Marked(line)) => {
                    let output = self.output.0.borrow();
                    let prefix = std::str::from_utf8(&output)
                        .unwrap()
                        .lines()
                        .rev()
                        .find_map(|line| line.strip_prefix("Reply with ")?.split_once(' '))
                        .expect("a dialog needs to print the prefix before reading")
                        .0;
                    format!("{prefix} {line}").into_bytes()
                }
                None => Vec::new(),
            };
            self.line = Cursor::new(bytes);
        }
        self.line.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.line.consume(amount);
    }
}

#[test]
fn plain_goal_inline_dialogs_use_fresh_replies_not_pending_chat_lines() {
    use InputLine::{Marked, Raw};
    let home = Directory::new();
    let project = Directory::new();
    let path = home.path().join("outside.txt");
    std::fs::write(&path, "outside fixture contents").unwrap();
    let questions = crate::json::parse(
        r#"{"questions":[
        {"id":"title","title":"Title","question":"What is the title?"},
        {"id":"body","title":"Body","question":"What is the body?"}
    ]}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion("", vec![tool_call("ask", "ask_user", questions)]),
        ),
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "outside",
                    "read",
                    Value::object([("path", Value::string(path.to_string_lossy()))]),
                )],
            ),
        ),
        (
            200,
            action(
                "proposal",
                "propose",
                &[("objective", "New model objective")],
            ),
        ),
        (
            200,
            action("done", "completed", &[("reason", "Verified the report")]),
        ),
    ]);
    let (mut agent, _) = frontend(&home, &project, &fixture.endpoint);
    agent.goals().create("Verify the report").unwrap();
    let mut output = Captured::default();
    let mut input = InlineInput {
        raw: VecDeque::from([
            Raw("queued chat\n"),
            Raw("/goal pause\n"),
            Marked("Fresh title\n"),
            Raw("Fresh body\n"),
            Raw("1\n"),
            Raw("2\n"),
            Marked("3\n"),
            Raw("1\n"),
            Marked("2\n"),
            Raw("1\n"),
            Marked("/cancel\n"),
        ]),
        line: Cursor::default(),
        output: output.clone(),
        queued: None,
    };
    run_plain(
        &mut agent,
        Work::Goal,
        &mut input,
        &mut output,
        &mut Vec::new(),
    )
    .unwrap();
    let requests = fixture.finish();
    let result_request = request_messages(&requests.last().unwrap().body);
    let result = |id| {
        result_request
            .iter()
            .find(|msg| msg.get("tool_call_id").and_then(Value::as_str) == Some(id))
            .unwrap()
            .get("content")
            .and_then(Value::as_str)
            .unwrap()
    };
    assert!(result("ask").contains("Fresh title") && result("ask").contains("Fresh body"));
    assert!(!result("ask").contains("queued chat") && !result("ask").contains("/goal pause"));
    assert!(
        result("outside").to_ascii_lowercase().contains("denied"),
        "{}",
        result("outside")
    );
    assert!(!result("outside").contains("outside fixture contents"));
    assert!(agent.permissions().grants().is_empty());
    assert!(result("proposal").contains("declined"));
    for line in ["queued chat\n", "/goal pause\n", "1\n", "2\n", "1\n"] {
        assert_eq!(input.ready_line().unwrap(), Poll::Ready(Some(line.into())));
    }
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
    // The local replacement still requires a marked reply, even after the
    // Goal completed and the deferred chat queue was fully drained.
    goal::command(&agent, "New local objective", &mut input, &mut output).unwrap();
    assert_eq!(input.next_line().unwrap().as_deref(), Some("1\n"));
    assert_eq!(
        agent.goals().current().unwrap().objective,
        "Verify the report"
    );
    assert_eq!(agent.goals().current().unwrap().status, Status::Completed);
    let output = output.0.borrow();
    assert_eq!(
        std::str::from_utf8(&output)
            .unwrap()
            .matches("Queued for chat.")
            .count(),
        6
    );
}
