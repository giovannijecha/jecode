use super::{Api, HttpFixture, Response, Service, Session, Value, delta, stream};
use crate::{agent::Agent, test_support::Directory, tools::Tools};
use std::process::Command;

const EXPECTED: &str = "JECODE_TEST_BROWSER_CATALOG_EXPECTED";

#[test]
fn advertised_browser_matches_the_discovered_executable() {
    if let Ok(expected) = std::env::var(EXPECTED) {
        check_requests(&expected);
        return;
    }

    let empty = Directory::new();
    let executable = std::env::current_exe().unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let test = format!("{module}::advertised_browser_matches_the_discovered_executable");
    for (expected, path) in [
        ("absent", empty.path().join("missing")),
        ("present", executable.clone()),
    ] {
        let output = Command::new(&executable)
            .args(["--exact", &test])
            .env(EXPECTED, expected)
            .env("JECODE_BROWSER", path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{expected}: {stdout}"
        );
    }
}

fn check_requests(expected: &str) {
    let reply = || {
        stream(
            vec![Value::object([
                ("type", Value::string("text")),
                ("text", Value::string("")),
            ])],
            vec![delta(0, "text_delta", "text", "Done")],
            "end_turn",
        )
    };
    let want_browser = expected == "present";
    let fixture = HttpFixture::streaming(vec![
        Response::Json(
            200,
            crate::json::parse(r#"{"data":[{"id":"claude-opus-5-5","max_input_tokens":1000000,"max_tokens":128000}],"has_more":false}"#).unwrap(),
        ),
        reply(),
        reply(),
        reply(),
    ]);
    let api = Api::fixture(
        Session::fixture("fixture-browser-catalog-token"),
        fixture.endpoint.trim_end_matches("/chat/completions"),
    );
    api.catalog().unwrap();
    let directory = Directory::new();
    let home = Directory::new();
    let create = || {
        let mut agent = Agent::with_backend(
            api.create("claude-opus-5-5".into()).unwrap(),
            Tools::new(directory.path()).unwrap(),
        );
        agent.modes().set_default(crate::mode::Mode::Full);
        agent.enable_sessions(home.path()).unwrap();
        agent
    };
    let mut agent = create();
    agent
        .run_turn("Inspect the tool catalog.", &mut |_| Ok(()))
        .unwrap();
    let id = agent.sessions().unwrap().id();
    drop(agent);

    if !want_browser {
        // A newly discovered executable must not change a saved tool prefix.
        std::fs::write(std::env::var_os("JECODE_BROWSER").unwrap(), b"fixture").unwrap();
    }
    let mut resumed = create();
    resumed.resume(&id).unwrap();
    resumed
        .run_turn("Continue the conversation.", &mut |_| Ok(()))
        .unwrap();
    resumed
        .start_new("claude-opus-5-5".into(), crate::effort::Effort::Default)
        .unwrap();
    resumed
        .run_turn("Start a separate conversation.", &mut |_| Ok(()))
        .unwrap();

    let requests = fixture.finish();
    let (_, requests) = requests.split_first().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].body.get("tools"), requests[1].body.get("tools"));
    for (request, expected) in requests.iter().zip([want_browser, want_browser, true]) {
        assert!(!request.body.encode().contains(crate::tools::NO_BROWSER));
        let system = request.body.get("system").unwrap().encode();
        assert_eq!(
            system.contains("search site in browser"),
            expected,
            "browser guidance"
        );
        let tools = request.body.get("tools").unwrap().as_array().unwrap();
        let named = |name| {
            tools
                .iter()
                .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
        };
        assert_eq!(
            named("browser").is_some(),
            expected,
            "browser tool availability"
        );
        let web = named("web")
            .unwrap()
            .get("description")
            .and_then(Value::as_str)
            .unwrap();
        assert_eq!(web.contains("Use browser"), expected);
        let mut names = named("steps").unwrap().get("input_schema").unwrap();
        for key in ["properties", "steps", "items", "properties", "tool", "enum"] {
            names = names.get(key).unwrap();
        }
        assert_eq!(
            names
                .as_array()
                .unwrap()
                .contains(&Value::string("browser")),
            expected
        );
    }
}
