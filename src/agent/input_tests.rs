use super::*;
use crate::{
    events::Event,
    inbox::Inbox,
    sessions::Input,
    test_support::{Directory, HttpFixture, Request, Response, completion, tool_call},
};
use std::sync::mpsc;

const STOP: &str =
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn agent(directory: &Directory, fixture: &HttpFixture) -> Agent {
    Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    )
}

fn content(text: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\n"
    )
}

/// Submits prompts as the interface does: queued, then recorded in its input.
fn send(inbox: &Inbox, prompts: &[&str]) {
    inbox.with(|entries| {
        for prompt in prompts {
            entries.push((*prompt).into()).unwrap();
        }
        entries.record();
    });
}

fn messages(request: &Request) -> Vec<(String, String)> {
    let text = |message: &Value, key| {
        message
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    crate::test_support::request_messages(&request.body)
        .iter()
        .filter(|message| text(message, "role") != "system")
        .map(|message| (text(message, "role"), text(message, "content")))
        .collect()
}

fn users(request: &Request) -> Vec<String> {
    messages(request)
        .into_iter()
        .filter(|(role, _)| role == "user")
        .map(|(_, content)| content)
        .collect()
}

/// Messages, accepted input and tool events in the order they were emitted.
fn describe(event: &Event) -> Option<String> {
    match event {
        Event::Message { text } => Some(format!("message {text}")),
        Event::Accepted { prompts } => Some(format!(
            "accepted {}",
            prompts
                .iter()
                .map(|prompt| prompt.text.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        Event::ToolFinished { id, .. } => Some(format!("tool {id}")),
        _ => None,
    }
}

#[test]
fn messages_sent_while_a_response_streams_join_the_next_request_once_in_order() {
    let directory = Directory::new();
    let (release, gate) = mpsc::channel();
    let fixture = HttpFixture::streaming(vec![
        Response::GatedStream {
            head: content("First."),
            tail: STOP.into(),
            release: gate,
        },
        Response::Json(200, completion("Second.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    let inbox = agent.inbox();
    let mut log = Vec::new();
    agent
        .run_turn("start", &mut |event| {
            if matches!(event, Event::Streaming { .. }) && log.is_empty() {
                // The response is mid-stream; it completes before the messages join.
                send(&inbox, &["one", "/model fixture/other", "two"]);
                release.send(()).unwrap();
            }
            log.extend(describe(&event));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        log,
        ["message First.", "accepted one, two", "message Second."]
    );
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(users(&requests[0]), ["start"]);
    assert_eq!(
        messages(&requests[1]),
        [
            ("user".into(), "start".into()),
            ("assistant".into(), "First.".into()),
            ("user".into(), "one".into()),
            ("user".into(), "two".into()),
        ]
    );
    inbox.with(|entries| {
        assert_eq!(entries.unacknowledged(), ["one", "two"]);
        assert_eq!(entries.pop_front().unwrap(), "/model fixture/other");
    });
}

#[test]
fn provider_receives_masked_initial_and_queued_messages() {
    const SECRET: &str = "fixture-provider-credential";
    let directory = Directory::new();
    let (release, gate) = mpsc::channel();
    let fixture = HttpFixture::streaming(vec![
        Response::GatedStream {
            head: content("First."),
            tail: STOP.into(),
            release: gate,
        },
        Response::Json(200, completion("Second.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent.include_credentials(crate::redact::Redactor::new(SECRET.into()));
    let inbox = agent.inbox();
    let mut release = Some(release);
    agent
        .run_turn(format!("initial: {SECRET}"), &mut |event| {
            if matches!(event, Event::Streaming { .. })
                && let Some(release) = release.take()
            {
                send(&inbox, &[&format!("queued: {SECRET}")]);
                release.send(()).unwrap();
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(users(&requests[0]), ["initial: [redacted]"]);
    assert_eq!(
        users(&requests[1]),
        ["initial: [redacted]", "queued: [redacted]"]
    );
}

#[test]
fn masks_account_tokens_replaced_while_a_turn_is_streaming() {
    const OLD: &str = "fixture-account-access-before";
    const NEW: &str = "fixture-account-access-renewed";
    let directory = Directory::new();
    let home = Directory::new();
    let account = |token| {
        crate::auth::openai::Store::fixture_account(home.path().to_path_buf(), token).unwrap();
    };
    account(OLD);
    let (release, gate) = mpsc::channel();
    let fixture = HttpFixture::streaming(vec![
        Response::GatedStream {
            head: content("First."),
            tail: STOP.into(),
            release: gate,
        },
        Response::Json(200, completion("Second.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent.use_account_mask(
        crate::auth::AccountMask::new(home.path(), &mut std::io::sink()).unwrap(),
    );
    let inbox = agent.inbox();
    let mut release = Some(release);
    agent
        .run_turn("Start", &mut |event| {
            if matches!(event, Event::Streaming { .. })
                && let Some(release) = release.take()
            {
                account(NEW);
                send(&inbox, &[&format!("{NEW} replaces {OLD}")]);
                release.send(()).unwrap();
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        users(&requests[1]),
        ["Start", "[redacted] replaces [redacted]"]
    );
}

#[test]
fn a_path_queued_during_a_tool_activates_its_rules_in_the_next_request() {
    let directory = Directory::new();
    std::fs::create_dir(directory.path().join("web")).unwrap();
    std::fs::write(directory.path().join("web/AGENTS.md"), "Web rules").unwrap();
    std::fs::write(directory.path().join("note.txt"), "A note").unwrap();
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "read-note",
                    "read",
                    Value::object([("path", Value::string("note.txt"))]),
                )],
            ),
        ),
        (200, completion("Done", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    let inbox = agent.inbox();
    agent
        .run_turn("Read the note", &mut |event| {
            if matches!(event, Event::ToolFinished { ref id, .. } if id == "read-note") {
                send(&inbox, &["Also check @web/app.ts"]);
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert!(crate::test_support::latest_snapshot(&requests[0].body).is_none());
    assert!(
        users(&requests[1])
            .iter()
            .any(|text| text == "Also check @web/app.ts")
    );
    let snapshot = crate::test_support::latest_snapshot(&requests[1].body);
    assert!(snapshot.is_some_and(|text| text.contains("Web rules")));
}

#[test]
fn skill_added_during_a_turn_joins_the_accepted_prompts_instruction_snapshot() {
    let directory = Directory::new();
    let home = Directory::new();
    let (release, gate) = mpsc::channel();
    let fixture = HttpFixture::streaming(vec![
        Response::GatedStream {
            head: content("First."),
            tail: STOP.into(),
            release: gate,
        },
        Response::Json(200, completion("Second.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent.enable_sessions(home.path()).unwrap();
    let inbox = agent.inbox();
    let mut queued = false;
    agent
        .run_turn("start", &mut |event| {
            if matches!(event, Event::Streaming { .. }) && !queued {
                queued = true;
                let package = home.path().join("skills/audit");
                std::fs::create_dir_all(&package).unwrap();
                std::fs::write(
                    package.join("SKILL.md"),
                    "---\nname: audit\ndescription: Audit a change.\n---\n\n# Audit\n",
                )
                .unwrap();
                send(&inbox, &["Use $audit now"]);
                release.send(()).unwrap();
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        users(&requests[1]).last().map(String::as_str),
        Some("Use $audit now")
    );
    assert!(
        crate::test_support::latest_snapshot(&requests[1].body)
            .unwrap()
            .contains("- audit: Audit a change. (skill:audit)")
    );
    let read = agent.execute_tool(&crate::backend::ToolCall {
        id: "read-new-skill".into(),
        name: "read".into(),
        arguments: Value::object([("path", Value::string("skill:audit"))]).encode(),
    });
    assert!(read.get("error").is_none(), "{}", read.encode());
}

#[test]
fn input_during_a_tool_batch_waits_for_every_result_and_later_responses_continue() {
    let directory = Directory::new();
    let write = |id: &str| {
        tool_call(
            id,
            "write",
            Value::object([
                ("path", Value::string(format!("{id}.txt"))),
                ("content", Value::string(id)),
            ]),
        )
    };
    let fixture = HttpFixture::new(vec![
        (200, completion("", vec![write("a"), write("b")])),
        (200, completion("Second.", vec![])),
        (200, completion("Third.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    let inbox = agent.inbox();
    let mut log = Vec::new();
    agent
        .run_turn("start", &mut |event| {
            match &event {
                Event::ToolStarted { id, .. } if id == "a" => send(&inbox, &["during tools"]),
                Event::Message { text } if text == "Second." => send(&inbox, &["at the end"]),
                _ => {}
            }
            log.extend(describe(&event));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        log,
        [
            "tool a",
            "tool b",
            "accepted during tools",
            "message Second.",
            "accepted at the end",
            "message Third.",
        ]
    );
    assert!(directory.path().join("a.txt").exists());
    assert!(directory.path().join("b.txt").exists());
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    let roles: Vec<_> = messages(&requests[1])
        .into_iter()
        .map(|(role, _)| role)
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool", "tool", "user"]);
    assert_eq!(users(&requests[2]), ["start", "during tools", "at the end"]);
}

#[test]
fn a_retry_is_rebuilt_with_messages_sent_while_it_waited() {
    let directory = Directory::new();
    let unavailable = Value::object([(
        "error",
        Value::object([
            ("code", Value::number(503)),
            ("message", Value::string("Provider unavailable")),
        ]),
    )]);
    let fixture = HttpFixture::new(vec![
        (503, unavailable),
        (200, completion("Recovered.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    let inbox = agent.inbox();
    agent
        .run_turn("start", &mut |event| {
            if matches!(event, Event::Recovering { .. }) {
                send(&inbox, &["while retrying"]);
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(users(&requests[0]), ["start"]);
    assert_eq!(users(&requests[1]), ["start", "while retrying"]);
}

#[test]
fn messages_sent_during_compaction_join_the_request_after_it() {
    let directory = Directory::new();
    let (mut agent, fixture, prompt) = compaction_tests::rejected_turn(&directory);
    let inbox = agent.inbox();
    let mut sent = false;
    agent
        .run_turn(prompt.as_str(), &mut |event| {
            if matches!(event, Event::Recovering { .. }) {
                return Err("Unexpected fixture request".into());
            }
            if matches!(event, Event::Maintenance { .. }) && !sent {
                send(&inbox, &["during compaction"]);
                sent = true;
            }
            Ok(())
        })
        .unwrap();
    let requests = fixture.finish();
    let final_request = requests.len() - 1;
    assert!(final_request >= 2);
    assert!(
        requests[..final_request]
            .iter()
            .all(|request| !request.body.encode().contains("during compaction"))
    );
    assert!(
        requests[1..final_request]
            .iter()
            .all(|request| request.body.get("tools").is_none())
    );
    assert!(requests[final_request].body.get("tools").is_some());
    assert_eq!(
        users(&requests[final_request])
            .iter()
            .filter(|text| text.as_str() == "during compaction")
            .count(),
        1
    );
    assert_eq!(
        users(&requests[final_request]).last().map(String::as_str),
        Some("during compaction")
    );
}

fn saved_agent(home: &Directory, directory: &Directory, fixture: &HttpFixture) -> Agent {
    let mut agent = agent(directory, fixture);
    agent.enable_sessions(home.path()).unwrap();
    agent
}

#[test]
fn a_failed_save_keeps_accepted_input_pending_and_out_of_the_conversation() {
    let pending_prompt = "pending-input-after-failed-save";
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("First.", vec![]))]);
    let mut agent = saved_agent(&home, &directory, &fixture);
    agent.prepare_turn("start").unwrap();
    let handle = agent.sessions().unwrap();
    let bucket = std::fs::read_dir(home.path().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let path = bucket.join(handle.id()).join("session.jsonl");
    let original = std::fs::metadata(&path).unwrap().permissions();
    let inbox = agent.inbox();
    let result = agent.run_turn("start", &mut |event| {
        if matches!(event, Event::Message { .. }) {
            send(&inbox, &[pending_prompt]);
            let mut permissions = original.clone();
            permissions.set_readonly(true);
            std::fs::set_permissions(&path, permissions).unwrap();
        }
        Ok(())
    });
    assert!(result.is_err());
    std::fs::set_permissions(&path, original).unwrap();
    assert_eq!(inbox.with(|entries| entries.len()), 1);
    assert!(inbox.with(|entries| entries.unacknowledged().is_empty()));
    assert!(!agent.archive().document().encode().contains(pending_prompt));
    agent.save_session().unwrap();
    assert!(!handle.snapshot().value().encode().contains(pending_prompt));
    fixture.finish();
}

#[test]
fn accepted_input_is_saved_once_even_when_the_interface_never_shows_it() {
    let home = Directory::new();
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("First.", vec![]))]);
    let mut agent = saved_agent(&home, &directory, &fixture);
    let inbox = agent.inbox();
    let handle = agent.sessions().unwrap();
    let error = agent
        .run_turn("start", &mut |event| match event {
            Event::Message { .. } => {
                send(&inbox, &["late"]);
                handle.input(Input {
                    queued: vec!["late".into()],
                    ..Input::default()
                });
                Ok(())
            }
            Event::Accepted { .. } => Err("Terminal output closed".into()),
            _ => Ok(()),
        })
        .unwrap_err();
    assert_eq!(error, "Terminal output closed");
    assert_eq!(inbox.with(|entries| entries.unacknowledged()), ["late"]);
    let id = handle.id();
    drop(handle);
    drop(agent);
    let unused = HttpFixture::new(vec![]);
    let mut resumed = saved_agent(&home, &directory, &unused);
    resumed.resume(&id).unwrap();
    let document = resumed.sessions().unwrap().snapshot();
    assert!(document.input.queued.is_empty());
    assert!(document.input.paused.is_none());
    let late = document
        .messages
        .iter()
        .filter(|message| message.get("content").and_then(Value::as_str) == Some("late"))
        .count();
    assert_eq!(late, 1);
    fixture.finish();
    unused.finish();
}

#[test]
fn plain_output_ignores_input_notifications_and_a_turn_without_input_closes() {
    let directory = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Plain answer.", vec![]))]);
    let mut agent = agent(&directory, &fixture);
    let (mut output, mut status) = (Vec::new(), Vec::new());
    let mut console = crate::console::Console::new(&mut output, &mut status);
    use crate::events::EventSink;
    console
        .emit(Event::Accepted {
            prompts: vec!["not shown".into()],
        })
        .unwrap();
    agent.run_turn("question", &mut console).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Plain answer."));
    assert!(!output.contains("not shown"));
    assert!(!String::from_utf8(status).unwrap().contains("not shown"));
    assert_eq!(fixture.finish().len(), 1);
}
