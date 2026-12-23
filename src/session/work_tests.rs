use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    config::{Settings, Store},
    json::{self, Value},
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Cursor, Read},
    rc::Rc,
};

fn agent(project: &Directory, endpoint: &str) -> Agent {
    Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    )
}

fn config(home: &Directory) -> SessionConfig {
    SessionConfig {
        store: Store::new(home.path().to_path_buf()),
        settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
    }
}

fn tool_result(agent: &Agent, id: &str) -> Value {
    agent
        .archive()
        .messages
        .lock()
        .unwrap()
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some(id))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .and_then(|text| json::parse(text).ok())
        .unwrap()
}

#[test]
fn plain_question_accepts_explicit_choice_free_text_and_dismissal() {
    for (answer, outcome, answers) in [
        (
            "1",
            "answered",
            Some(r#"[{"choices":["csv"],"id":"format","text":""}]"#),
        ),
        (
            "Use JSON",
            "answered",
            Some(r#"[{"choices":[],"id":"format","text":"Use JSON"}]"#),
        ),
        ("/dismiss", "dismissed", None),
    ] {
        let project = Directory::new();
        let home = Directory::new();
        let question = json::parse(
            r#"{"questions":[{"id":"format","title":"Format","question":"Which export format?",
            "options":[{"id":"csv","label":"CSV","recommended":true}]}]}"#,
        )
        .unwrap();
        let fixture = HttpFixture::new(vec![
            (
                200,
                completion("", vec![tool_call("ask-1", "ask_user", question)]),
            ),
            (200, completion("Decision received", vec![])),
        ]);
        let mut agent = agent(&project, &fixture.endpoint);
        let mut output = Vec::new();
        chat(
            &mut agent,
            &mut config(&home),
            &mut Cursor::new(format!("Export the report\n{answer}\n/exit\n")),
            &mut output,
            &mut Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let result = tool_result(&agent, "ask-1");
        assert_eq!(result.get("outcome").and_then(Value::as_str), Some(outcome));
        assert_eq!(result.get("answers").map(Value::encode).as_deref(), answers);
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("Which export format?")
        );
        assert_eq!(fixture.finish().len(), 2);
    }
}

#[test]
fn plain_todo_reads_persisted_plan_without_a_model_request() {
    let project = Directory::new();
    let home = Directory::new();
    let plan = json::parse(
        r#"{"action":"set","title":"CSV export","tasks":[
            {"id":"t1","title":"Inspect report","status":"done","note":"Filters verified."},
            {"id":"t2","title":"Verify export","status":"pending"}
        ]}"#,
    )
    .unwrap();
    let update = json::parse(
        r#"{"action":"update","tasks":[
            {"id":"t2","status":"blocked","note":"Missing sample data"}
        ]}"#,
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion("", vec![tool_call("todo-1", "todo_list", plan)]),
        ),
        (
            200,
            completion("", vec![tool_call("todo-2", "todo_list", update)]),
        ),
        (200, completion("The export plan is recorded.", vec![])),
    ]);
    let mut first = agent(&project, &fixture.endpoint);
    let mut output = Vec::new();
    chat(
        &mut first,
        &mut config(&home),
        &mut Cursor::new("Implement CSV export\n/todo\n/exit\n"),
        &mut output,
        &mut Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    let expected = "Todo · CSV export · 1 of 2 done\n 1  Inspect report  done\n 2  Verify export  blocked  Missing sample data";
    assert!(output.contains(expected), "{output}");
    let updated = first.todo_plan().unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(tool_result(&first, "todo-2"), updated.value());
    assert!(
        !output.contains("Filters verified."),
        "ordinary notes stay for the model"
    );
    let id = first.sessions().unwrap().id();
    drop(first);
    let mut resumed = agent(&project, &fixture.endpoint);
    let mut output = Vec::new();
    chat_with_resume(
        &mut resumed,
        &mut config(&home),
        &mut Cursor::new("/todo\n/exit\n"),
        &mut output,
        &mut Vec::new(),
        Some(id),
        Vec::new(),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(resumed.todo_plan().unwrap(), updated);
    assert!(String::from_utf8(output).unwrap().contains(expected));
    assert_eq!(fixture.finish().len(), 3);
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
fn plain_resume_prioritizes_submitted_input_and_delivers_the_open_report_once() {
    const REPORT: &str = "Fixture result from the collaborator";
    const MESSAGE: &str = "Check the latest report";
    for submitted in [true, false] {
        let home = Directory::new();
        let project = Directory::new();
        let fixture = HttpFixture::new(vec![(200, completion("Report checked", vec![]))]);
        let mut original = agent(&project, &fixture.endpoint);
        original.enable_sessions(home.path()).unwrap();
        let id = original.sessions().unwrap().id();
        let record = Value::object([
            ("id", Value::string("a1")),
            ("number", Value::number(1)),
            ("title", Value::string("Read the fixture")),
            ("state", Value::string("returned")),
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

        let mut resumed = agent(&project, &fixture.endpoint);
        resumed.enable_sessions(home.path()).unwrap();
        let mut output = Captured::default();
        let mut input = InlineInput {
            raw: VecDeque::from([InputLine::Raw("/exit\n")]),
            line: Cursor::default(),
            output: output.clone(),
            queued: submitted.then(|| VecDeque::from([format!("{MESSAGE}\n")])),
        };
        chat_inner(
            &mut resumed,
            &mut config(&home),
            &mut input,
            &mut output,
            &mut Vec::new(),
            Vec::new(),
            ChatStart {
                resume: Some(Some(id)),
                ..ChatStart::default()
            },
        )
        .unwrap();
        let requests = fixture.finish();
        assert_eq!(requests.len(), 1);
        let body = requests[0].body.encode();
        assert_eq!(body.matches(REPORT).count(), 1);
        assert_eq!(body.contains(MESSAGE), submitted);
        assert!(input.queued.is_some(), "automatic work reads ahead");
    }
}

#[test]
fn plain_question_uses_fresh_replies_not_pending_chat_lines() {
    use InputLine::{Marked, Raw};
    let home = Directory::new();
    let project = Directory::new();
    let questions = json::parse(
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
        (200, completion("Report updated", vec![])),
    ]);
    let mut agent = agent(&project, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    let mut output = Captured::default();
    let mut input = InlineInput {
        raw: VecDeque::from([
            Raw("queued chat\n"),
            Raw("/todo\n"),
            Marked("Fresh title\n"),
            Raw("Fresh body\n"),
        ]),
        line: Cursor::default(),
        output: output.clone(),
        queued: Some(VecDeque::new()),
    };
    run_plain(
        &mut agent,
        Work::Turn(Prompt::plain("Update the report")),
        &mut input,
        &mut output,
        &mut Vec::new(),
    )
    .unwrap();
    let result = tool_result(&agent, "ask").encode();
    assert!(result.contains("Fresh title") && result.contains("Fresh body"));
    assert!(!result.contains("queued chat") && !result.contains("/todo"));
    for line in ["queued chat\n", "/todo\n"] {
        assert_eq!(input.ready_line().unwrap(), Poll::Ready(Some(line.into())));
    }
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn eof_during_a_prefixed_question_preserves_prior_chat_as_unsent_text() {
    let home = Directory::new();
    let project = Directory::new();
    let ask =
        json::parse(r#"{"questions":[{"id":"title","title":"Title","question":"What title?"}]}"#)
            .unwrap();
    let fixture = HttpFixture::new(vec![(
        200,
        completion("", vec![tool_call("ask", "ask_user", ask)]),
    )]);
    let mut parent = agent(&project, &fixture.endpoint);
    parent.enable_sessions(home.path()).unwrap();
    let mut output = Captured::default();
    let mut input = InlineInput {
        raw: VecDeque::from([
            InputLine::Raw("queued chat\r\n"),
            InputLine::Raw("    indented code\n"),
            InputLine::Raw("/todo\n"),
        ]),
        line: Cursor::default(),
        output: output.clone(),
        queued: Some(VecDeque::new()),
    };
    run_plain(
        &mut parent,
        Work::Turn(Prompt::plain("Start")),
        &mut input,
        &mut output,
        &mut Vec::new(),
    )
    .unwrap();
    assert!(parent.has_pending_question());
    assert!(input.queued_line().is_none());
    let id = parent.sessions().unwrap().id();
    drop(parent);
    let mut resumed = agent(&project, &fixture.endpoint);
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert!(resumed.has_pending_question());
    let saved = resumed.sessions().unwrap().snapshot();
    assert_eq!(
        saved.input.paused.unwrap().text,
        "queued chat\n    indented code\n/todo"
    );
    assert!(saved.input.queued.is_empty());
    assert!(
        !saved
            .messages
            .iter()
            .any(|message| message.get("content").and_then(Value::as_str) == Some("queued chat"))
    );
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn plain_reports_charges_once_on_status_even_after_an_incomplete_response() {
    let project = Directory::new();
    let home = Directory::new();
    let reply = |finish: &str| {
        json::parse(&format!(r#"{{"provider":"One\nisolated-fixture-key","usage":{{"cost":0.004}},"choices":[{{"message":{{"role":"assistant","content":"Answer"}},"finish_reason":"{finish}"}}]}}"#)).unwrap()
    };
    let fixture = HttpFixture::new(vec![(200, reply("stop")), (200, reply("length"))]);
    let mut agent = agent(&project, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    let mut output = Vec::new();
    let mut status = Vec::new();
    for (prompt, success) in [("First", true), ("Next", false), ("", false)] {
        let result = run_plain(
            &mut agent,
            Work::Turn(Prompt::plain(prompt)),
            &mut lines::Blocking(&mut Cursor::new(Vec::<u8>::new())),
            &mut output,
            &mut status,
        );
        assert_eq!(result.is_ok(), success, "{result:?}");
    }
    let text = String::from_utf8(status).unwrap();
    assert!(!text.contains("isolated-fixture-key"));
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("Served by One ") && line.contains("$0.004 charged"))
            .count(),
        2,
        "{text}"
    );
    assert!(!String::from_utf8(output).unwrap().contains("charged"));
    assert_eq!(fixture.finish().len(), 2);
}
