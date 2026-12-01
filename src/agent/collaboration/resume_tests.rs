use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    test_support::{Directory, HttpFixture, completion, tool_call},
};

#[test]
fn resumed_isolated_work_integrates_a_follow_up_that_restores_the_original() {
    let project = Directory::new();
    let home = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Finished", vec![]))]);
    let make_agent = || {
        let mut agent = Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(project.path()).unwrap(),
        );
        agent.enable_sessions(home.path()).unwrap();
        agent
    };
    let diff = Value::object([
        ("action", Value::string("diff")),
        ("id", Value::string("a1")),
        ("path", Value::string("file.txt")),
    ]);
    let apply = |agent: &mut Agent, review: &Value| {
        let result = agent
            .agent_tool(&Value::object([
                ("action", Value::string("integrate")),
                ("id", Value::string("a1")),
                ("paths", Value::Array(vec![Value::string("file.txt")])),
                (
                    "expected_review_token",
                    review.get("review_token").unwrap().clone(),
                ),
            ]))
            .unwrap();
        assert_eq!(
            result.get("applied").unwrap().as_array().unwrap(),
            &[Value::string("file.txt")]
        );
    };
    let parent_path = project.path().join("file.txt");
    std::fs::write(&parent_path, "original\n").unwrap();
    let mut parent = make_agent();
    parent
        .agent_tool(&super::recovery_tests::create("isolated"))
        .unwrap();
    parent
        .collaboration()
        .wait(
            Some("a1"),
            Duration::from_secs(5),
            &crate::cancel::Cancellation::default(),
        )
        .unwrap();
    let child_path = parent
        .collaboration()
        .workspace("a1")
        .unwrap()
        .root()
        .join("file.txt");
    std::fs::write(&child_path, "version one\n").unwrap();
    let first = parent.agent_tool(&diff).unwrap();
    apply(&mut parent, &first);
    assert_eq!(
        std::fs::read_to_string(&parent_path).unwrap(),
        "version one\n"
    );
    std::fs::write(&child_path, "original\n").unwrap();
    let id = parent.sessions().unwrap().id();
    parent.save_session().unwrap();
    drop(parent);

    let mut resumed = make_agent();
    resumed.resume(&id).unwrap();
    let next = resumed.agent_tool(&diff).unwrap();
    let content = |page: &str| {
        next.get(page)
            .unwrap()
            .get("content")
            .and_then(Value::as_str)
    };
    assert_eq!(content("before"), Some("version one\n"));
    assert_eq!(content("after"), Some("original\n"));
    assert_ne!(first.get("review_token"), next.get("review_token"));
    apply(&mut resumed, &next);
    assert_eq!(std::fs::read_to_string(&parent_path).unwrap(), "original\n");
    resumed
        .agent_tool(&super::recovery_tests::action("close"))
        .unwrap();
    assert_eq!(fixture.finish().len(), 1);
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
