use super::*;
use crate::sessions::{Record, Store};

#[test]
fn yielded_steps_keep_running_without_failing_the_batch() {
    let directory = Directory::new();
    let home = Directory::new();
    let write = |path| {
        Value::object([
            ("tool", Value::string("write")),
            (
                "arguments",
                Value::object([
                    ("path", Value::string(path)),
                    ("content", Value::string("planned")),
                ]),
            ),
        ])
    };
    let command = |wait: Option<usize>| {
        let mut arguments = Value::object([("command", Value::string(gate("go")))]);
        if let (Some(wait), Value::Object(fields)) = (wait, &mut arguments) {
            fields.insert("wait_ms".into(), Value::number(wait));
        }
        Value::object([("tool", Value::string("bash")), ("arguments", arguments)])
    };
    let steps = |id, entries| {
        tool_call(
            id,
            "steps",
            Value::object([("steps", Value::Array(entries))]),
        )
    };
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    steps("last", vec![command(None)]),
                    steps("blocked", vec![command(None), write("skipped.txt")]),
                    steps("explicit", vec![command(Some(0)), write("after.txt")]),
                ],
            ),
        ),
        (200, completion("Done.", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture.endpoint);
    agent.enable_sessions(home.path()).unwrap();
    agent.tools.set_default_wait(Duration::from_millis(50));
    let mut live_cards = Vec::new();
    agent
        .run_turn("Run the commands", &mut |event| {
            if let Event::ToolFinished { id, name, .. } = event {
                live_cards.push((id, name));
            }
            Ok(())
        })
        .unwrap();
    agent.save_session().unwrap();
    let store = Store::new(home.path().to_path_buf(), directory.path()).unwrap();
    let saved = store.read(&agent.sessions().unwrap().id()).unwrap();
    let observer = agent.processes();
    let running = observer.processes().unwrap();
    let mut process_ids = Vec::new();
    for (id, yielded) in [("last", true), ("blocked", true), ("explicit", false)] {
        let message = saved
            .messages
            .iter()
            .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some(id))
            .unwrap();
        assert_eq!(message.get("is_error"), None, "{id}: {message:?}");
        let result = crate::json::parse(message.get("content").unwrap().as_str().unwrap()).unwrap();
        let (first, rest) = result
            .get("steps")
            .unwrap()
            .as_array()
            .unwrap()
            .split_first()
            .unwrap();
        let receipt = first.get("result").unwrap();
        assert_eq!(
            receipt.get("status").and_then(Value::as_str),
            Some("running")
        );
        assert_eq!(
            receipt.get("yielded"),
            yielded.then_some(&Value::Bool(true))
        );
        match (id, rest) {
            ("last", []) => (),
            ("blocked", [later]) => {
                assert_eq!(
                    later.get("outcome").and_then(Value::as_str),
                    Some("not_run")
                );
                assert!(later.get("result").is_none());
            }
            ("explicit", [later]) => assert!(later.get("result").is_some()),
            _ => panic!("unexpected steps for {id}: {rest:?}"),
        }
        let process_id = receipt.get("process_id").unwrap().as_str().unwrap();
        assert!(
            running
                .iter()
                .any(|process| process.id == process_id && process.status == "running")
        );
        process_ids.push(process_id.to_string());
    }
    assert!(!directory.path().join("skipped.txt").exists());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("after.txt")).unwrap(),
        "planned"
    );
    assert_eq!(
        live_cards,
        [
            ("last_s1", "bash"),
            ("blocked_s1", "bash"),
            ("explicit_s1", "bash"),
            ("explicit_s2", "write")
        ]
        .map(|(id, name)| (id.to_string(), name.to_string()))
    );
    let saved_cards: Vec<_> = saved
        .records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Tool { id, name, .. } => Some((id, name)),
            _ => None,
        })
        .collect();
    assert_eq!(saved_cards, live_cards);

    release(&directory, "go");
    wait_for(|| observer.completions_since(0).1.len() == process_ids.len());
    for finished in observer.completions_since(0).1 {
        assert!(process_ids.contains(&finished.id));
        assert_eq!(finished.status, "exited");
        assert_eq!(finished.exit_code, Some(0));
    }
    assert_eq!(fixture.finish().len(), 2);
}
