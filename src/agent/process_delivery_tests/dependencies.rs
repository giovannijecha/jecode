use super::*;
use crate::sessions::{Record, Store};

#[test]
fn unfinished_commands_block_only_conditional_calls_and_survive_the_turn() {
    let directory = Directory::new();
    let home = Directory::new();
    let write = |path: &str, policy: &str| {
        tool_call(
            path,
            "write",
            Value::object([
                ("path", Value::string(path)),
                ("content", Value::string("planned")),
                ("execution", Value::string(policy)),
            ]),
        )
    };
    let command = |id: &str, wait: Option<usize>| {
        let mut args = Value::object([("command", Value::string(gate("go")))]);
        if let (Some(wait), Value::Object(fields)) = (wait, &mut args) {
            fields.insert("wait_ms".into(), Value::number(wait));
        }
        tool_call(id, "bash", args)
    };
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    command("default", None),
                    write("skipped.txt", "after_success"),
                    command("explicit", Some(0)),
                    write("also-skipped.txt", "after_success"),
                    write("after.txt", "serial"),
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
    for (id, yielded) in [("default", true), ("explicit", false)] {
        let message = saved
            .messages
            .iter()
            .find(|m| m.get("tool_call_id").and_then(Value::as_str) == Some(id))
            .unwrap();
        assert!(message.get("is_error").is_none());
        let receipt =
            crate::json::parse(message.get("content").unwrap().as_str().unwrap()).unwrap();
        assert_eq!(
            receipt.get("status").and_then(Value::as_str),
            Some("running")
        );
        assert_eq!(receipt.get("yielded").is_some(), yielded);
        let pid = receipt.get("process_id").and_then(Value::as_str).unwrap();
        assert!(running.iter().any(|process| process.id == pid));
        process_ids.push(pid.to_owned());
    }
    assert!(!directory.path().join("skipped.txt").exists());
    assert!(!directory.path().join("also-skipped.txt").exists());
    assert!(directory.path().join("after.txt").exists());
    assert_eq!(live_cards.len(), 5);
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
