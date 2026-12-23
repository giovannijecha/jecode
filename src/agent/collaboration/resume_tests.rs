use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture, completion, tool_call},
};
use std::fs;

#[test]
fn resume_and_close_leave_an_unclaimed_historical_copy_untouched() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![
        (200, completion("Seeded", vec![])),
        (200, completion("Checked", vec![])),
    ]);
    let make_agent = || {
        let mut agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(project.path()).unwrap(),
        );
        agent.enable_sessions(home.path()).unwrap();
        agent
    };
    let mut original = make_agent();
    original.run_turn("Seed", &mut |_| Ok(())).unwrap();
    let id = original.sessions().unwrap().id();
    original.save_session().unwrap();

    // An earlier setup could stop after saving its ownership marker but
    // before recording a creation receipt. No current assignment owns it.
    let storage = original
        .sessions()
        .unwrap()
        .store()
        .collaboration(&id)
        .join("a1");
    fs::create_dir_all(storage.join("tree")).unwrap();
    fs::create_dir(storage.join("base")).unwrap();
    let owner = Value::object([
        ("id", Value::string("a1")),
        ("mode", Value::string("isolated")),
        (
            "project",
            Value::string(project.path().canonicalize().unwrap().to_string_lossy()),
        ),
        (
            "storage",
            Value::string(storage.canonicalize().unwrap().to_string_lossy()),
        ),
    ]);
    let marker = Value::object([
        ("owner", owner),
        ("ready", Value::Bool(true)),
        ("entries", Value::Object(Default::default())),
    ])
    .encode();
    let files = [
        (storage.join("baseline.json"), marker.as_str()),
        (storage.join("base/file.txt"), "source"),
        (storage.join("tree/file.txt"), "personal changes"),
    ];
    for (path, text) in &files {
        fs::write(path, text).unwrap();
    }
    let check_files = || {
        for (path, text) in &files {
            assert_eq!(fs::read_to_string(path).unwrap(), *text);
        }
    };
    let mut resumed = make_agent();
    assert!(resumed.resume(&id).unwrap_err().contains("already open"));
    check_files();
    drop(original);
    resumed.resume(&id).unwrap();
    check_files();

    // Reusing the ID in the shared project must not claim that directory.
    resumed.agent_tool(&super::tests::create()).unwrap();
    let records = resumed
        .collaboration()
        .wait(Some("a1"), Duration::from_secs(5), &resumed.cancellation)
        .unwrap();
    assert_eq!(
        records[0].get("state").and_then(Value::as_str),
        Some("returned")
    );
    resumed
        .agent_tool(&super::recovery_tests::action("close"))
        .unwrap();
    assert!(resumed.collaboration().snapshot().is_empty());
    check_files();
    resumed
        .delete_session(&id, "fixture/model".into(), crate::effort::Effort::Default)
        .unwrap();
    check_files();
    assert_eq!(fixture.finish().len(), 2);
}

#[test]
fn historical_receipts_survive_resume_without_reopening_retired_assignments() {
    let project = Directory::new();
    let home = Directory::new();
    let make_agent = || {
        let mut agent = Agent::new(
            OpenRouter::fixture("http://127.0.0.1:1".into()),
            Tools::new(project.path()).unwrap(),
        );
        agent.enable_sessions(home.path()).unwrap();
        agent
    };
    let original = make_agent();
    original.messages.lock().unwrap().push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Inspect")),
    ]));
    original.save_session().unwrap();
    let id = original.sessions().unwrap().id();
    let directory = original.sessions().unwrap().store().collaboration(&id);
    let copy = directory.join("a1/tree");
    fs::create_dir_all(&copy).unwrap();
    let draft = copy.join("draft.txt");
    fs::write(&draft, "unfinished work").unwrap();
    let historical = |number: usize, mode: &str, closed: bool, path: &Path| {
        Value::object([
            ("id", Value::string(format!("a{number}"))),
            ("number", Value::number(number)),
            ("state", Value::string("returned")),
            ("workspace", Value::string(mode)),
            ("workspace_closed", Value::Bool(closed)),
            ("directory", Value::string(path.to_string_lossy())),
            ("log", Value::Array(vec![])),
        ])
    };
    let event = Value::object([
        ("type", Value::string("collaboration")),
        ("kind", Value::string("closed")),
        ("sequence", Value::number(1)),
        ("id", Value::string("a2")),
        (
            "records",
            Value::Array(vec![
                historical(1, "isolated", false, &copy),
                historical(2, "shared", true, project.path()),
            ]),
        ),
    ]);
    let saved = original
        .sessions()
        .unwrap()
        .append_event(&original.archive(), event)
        .unwrap();
    drop(original);

    let mut resumed = make_agent();
    resumed.resume(&id).unwrap();
    assert!(resumed.collaboration().snapshot().is_empty());
    assert_eq!(resumed.collaboration().events_since(0).1, [saved]);
    // A later snapshot no longer contains either historical assignment.
    resumed
        .collaboration()
        .receipt("created", None, 0, "Agents", vec![])
        .unwrap();
    assert_eq!(fs::read_to_string(&draft).unwrap(), "unfinished work");
    resumed
        .delete_session(&id, "fixture/model".into(), crate::effort::Effort::Default)
        .unwrap();
    assert_eq!(fs::read_to_string(&draft).unwrap(), "unfinished work");
    let manifest =
        crate::json::parse(&fs::read_to_string(directory.join("parent-2.json")).unwrap()).unwrap();
    let records = manifest.get("records").and_then(Value::as_array).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[0].get("directory").and_then(Value::as_str),
        copy.to_str()
    );
    assert_eq!(records[1].get("closed"), Some(&Value::Bool(true)));
}

#[test]
fn resume_returns_open_reports_to_main_once_and_closed_history_stays_closed() {
    for reviewed in [false, true] {
        let project = Directory::new();
        let home = Directory::new();
        let review = Value::object([
            ("action", Value::string("review")),
            ("id", Value::string("a1")),
            ("report_version", Value::number(1)),
            ("note", Value::string("Checked the reported result")),
        ]);
        let close = Value::object([
            ("action", Value::string("close")),
            ("id", Value::string("a1")),
        ]);
        let mut replies = vec![(200, completion("Original child report", vec![]))];
        if !reviewed {
            replies.push((
                200,
                completion(
                    "Checked the result",
                    vec![tool_call("review", "agent", review.clone())],
                ),
            ));
        }
        replies.push((
            200,
            completion("", vec![tool_call("close", "agent", close)]),
        ));
        replies.push((200, completion("Assignment closed", vec![])));
        let expected_requests = replies.len();
        let fixture = HttpFixture::new(replies);
        let make_agent = || {
            Agent::new(
                OpenRouter::fixture(fixture.endpoint.clone()),
                Tools::new(project.path()).unwrap(),
            )
        };
        let mut original = make_agent();
        original.enable_sessions(home.path()).unwrap();
        original.agent_tool(&super::tests::create()).unwrap();
        original
            .collaboration()
            .wait(
                Some("a1"),
                Duration::from_secs(5),
                &crate::cancel::Cancellation::default(),
            )
            .unwrap();
        if reviewed {
            original.agent_tool(&review).unwrap();
        }
        let id = original.sessions().unwrap().id();
        original.save_session().unwrap();
        drop(original);

        let mut resumed = make_agent();
        resumed.enable_sessions(home.path()).unwrap();
        resumed.resume(&id).unwrap();
        assert!(resumed.has_open_collaboration_report());
        assert_eq!(
            resumed.collaboration().snapshot()[0].get("reviewed"),
            Some(&Value::Bool(reviewed)),
            "resume must not fabricate a review",
        );
        assert!(resumed.continue_collaboration(&mut |_| Ok(())).unwrap());
        assert!(!resumed.continue_collaboration(&mut |_| Ok(())).unwrap());
        assert!(resumed.collaboration().snapshot().is_empty());
        assert!(!resumed.has_open_collaboration_report());
        assert!(
            resumed
                .archive()
                .messages
                .lock()
                .unwrap()
                .iter()
                .all(|message| { message.get("role").and_then(Value::as_str) != Some("user") }),
            "continuation must not invent user input"
        );
        drop(resumed);

        let mut reopened = make_agent();
        reopened.enable_sessions(home.path()).unwrap();
        reopened.resume(&id).unwrap();
        assert!(!reopened.has_open_collaboration_report());
        assert!(!reopened.continue_collaboration(&mut |_| Ok(())).unwrap());
        assert!(reopened.collaboration().snapshot().is_empty());
        let requests = fixture.finish();
        assert_eq!(requests.len(), expected_requests);
        assert!(requests[1].body.encode().contains("Original child report"));
        let continued = requests[1].body.get("messages").and_then(Value::as_array);
        assert_eq!(
            continued
                .and_then(|messages| messages.last())
                .and_then(|message| message.get("role"))
                .and_then(Value::as_str),
            Some("user"),
            "a continuation request must end with a user turn"
        );
    }
}
