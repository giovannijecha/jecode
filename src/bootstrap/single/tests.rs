use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    cancel::Cancellation,
    effort::Effort,
    json, process,
    sessions::{Handle, Store},
    test_support::{Directory, HttpFixture, completion},
    tools::Tools,
};
use std::{process::Command, time::Duration};

#[test]
fn only_an_interactive_text_run_suggests_the_saved_conversation_on_stderr() {
    assert_eq!(Format::select(true, true, true, true), Format::Json);
    assert_eq!(Format::select(false, false, true, true), Format::Text);
    assert_eq!(Format::select(false, true, false, true), Format::Text);
    assert_eq!(Format::select(false, true, true, false), Format::Text);
    let home = Directory::new();
    let project = Directory::new();
    let fixture = HttpFixture::new(vec![(200, completion("Report", vec![]))]);
    let mut agent = Agent::for_run(
        Box::new(OpenRouter::fixture(fixture.endpoint.clone())),
        Tools::new(project.path()).unwrap(),
        crate::mode::Mode::Inspect,
        crate::agent::ProcessResume::None,
    );
    agent.enable_sessions(home.path()).unwrap();
    let (mut output, mut status) = (Vec::new(), Vec::new());
    run(
        &mut agent,
        Prompt::new("Analyze".into(), vec![]),
        Format::select(false, true, true, true),
        &mut output,
        &mut status,
    )
    .unwrap();
    drop(agent);
    let store = Store::new(home.path().to_path_buf(), project.path()).unwrap();
    let code = store.code_for(&store.list().unwrap().sessions[0].id);
    assert_eq!(String::from_utf8(output).unwrap().trim(), "Report");
    assert!(
        String::from_utf8(status)
            .unwrap()
            .ends_with(&format!("jecode resume {code}\n"))
    );
}

#[test]
fn piped_one_shots_make_one_provider_request_and_save_only_completion_usage() {
    for (json, output_error) in [(true, false), (false, false), (true, true)] {
        let home = Directory::new();
        let project = Directory::new();
        let mut reply = completion("Main answer", vec![]);
        if let Value::Object(fields) = &mut reply {
            fields.insert("provider".into(), Value::string("FixtureHost"));
            fields.insert(
                "usage".into(),
                Value::object([
                    ("cost", Value::number(0.003)),
                    ("prompt_tokens", Value::number(73)),
                    ("completion_tokens", Value::number(4)),
                ]),
            );
        }
        // Keep listening for an unexpected second request until the child exits.
        let fixture = HttpFixture::new(vec![(200, reply); 2]);
        let store = Store::new(home.path().to_path_buf(), project.path()).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "bootstrap::single::tests::single_process_fixture",
                "--ignored",
                "--nocapture",
                "--format=terse",
            ])
            .env("JECODE_SINGLE_HOME", home.path())
            .env("JECODE_SINGLE_PROJECT", project.path())
            .env("JECODE_SINGLE_ENDPOINT", &fixture.endpoint)
            .env("JECODE_SINGLE_JSON", if json { "true" } else { "false" })
            .env(
                "JECODE_SINGLE_OUTPUT_ERROR",
                if output_error { "true" } else { "false" },
            )
            .env_remove("OPENROUTER_API_KEY")
            .env_remove("OPENROUTER_MODEL");
        let output = process::run_observed(
            &mut command,
            Some(b"First request from stdin".to_vec()),
            Duration::from_secs(30),
            128 * 1024,
            &Cancellation::default(),
            None,
            &mut |_| Ok(()),
        )
        .unwrap();
        assert!(!output.timed_out && !output.cancelled);
        assert_eq!(
            output.exit_code,
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Main answer"), "{stdout}");
        assert!(!stdout.contains("FixtureHost"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stdout.contains("jecode resume") && !stderr.contains("jecode resume"));
        assert_eq!(
            stderr.contains("Served by FixtureHost · $0.003 charged"),
            !json,
            "{stderr}"
        );
        let requests = fixture.finish_received();
        assert_eq!(requests.len(), 1);
        let request = &requests[0].body;
        let tools = request.get("tools").unwrap().as_array().unwrap();
        let offers = |name| {
            tools.iter().any(|tool| {
                tool.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    == Some(name)
            })
        };
        assert!(offers("agent"));
        assert!(!offers("ask_user"));
        assert!(request.encode().contains("First request from stdin"));

        let id = store.list().unwrap().sessions[0].id.clone();
        let (handle, _) = Handle::open(store, &id, crate::redact::Redactor::empty()).unwrap();
        let saved = handle.snapshot();
        assert!(saved.title.is_none());
        let sent = &request.get("messages").unwrap().as_array().unwrap()[0];
        let content = sent.get("content").unwrap().as_str().unwrap();
        assert!(content.contains(r#""background_resume":"none""#));
        assert_eq!(saved.messages[0].get("content"), sent.get("content"));
        assert!(saved.events.iter().all(|event| {
            event.get("operation").and_then(Value::as_str) != Some("session_title")
        }));
        let timings = saved
            .events
            .iter()
            .filter(|event| event.get("type").and_then(Value::as_str) == Some("request_timing"))
            .collect::<Vec<_>>();
        assert_eq!(timings.len(), 1);
        let timing = timings[0];
        assert_eq!(
            timing.get("operation").and_then(Value::as_str),
            Some("completion")
        );
        assert_eq!(
            timing.get("status").and_then(Value::as_str),
            Some("complete")
        );
        assert_eq!(
            timing.get("input_tokens").and_then(Value::as_usize),
            Some(73)
        );
        assert_eq!(
            timing.get("output_tokens").and_then(Value::as_usize),
            Some(4)
        );
        if json {
            let values = stdout
                .lines()
                .filter_map(|line| json::parse(line).ok())
                .collect::<Vec<_>>();
            let result = values
                .iter()
                .find(|value| value.get("type").and_then(Value::as_str) == Some("result"))
                .unwrap();
            assert!(result.get("goal").is_none());
            assert_eq!(result.get("mode").and_then(Value::as_str), Some("full"));
            assert!(result.get("permissions").is_none());
            assert_eq!(
                result.get("status").and_then(Value::as_str),
                Some(if output_error { "failed" } else { "completed" })
            );
            if output_error {
                assert!(
                    result
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap()
                        .contains("fixture output failed")
                );
            }
            assert_eq!(result.get("effort").and_then(Value::as_str), Some("high"));
            assert_eq!(
                result.get("session_id").and_then(Value::as_str),
                Some(id.as_str())
            );
        }
    }
}

struct Output<W> {
    inner: W,
    fail_once: bool,
}

impl<W: Write> Write for Output<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.fail_once && String::from_utf8_lossy(bytes).contains("\"type\":\"message\"") {
            self.fail_once = false;
            self.inner.write_all(bytes)?;
            self.inner.write_all(b"\n")?;
            self.inner.flush()?;
            return Err(std::io::Error::other("fixture output failed"));
        }
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[test]
#[ignore = "owned subprocess fixture; launched by the one-shot test"]
fn single_process_fixture() {
    let home = std::path::PathBuf::from(std::env::var_os("JECODE_SINGLE_HOME").unwrap());
    let project = std::path::PathBuf::from(std::env::var_os("JECODE_SINGLE_PROJECT").unwrap());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-fixtures")
        .canonicalize()
        .unwrap();
    assert!(home.canonicalize().unwrap().starts_with(&root));
    assert!(project.canonicalize().unwrap().starts_with(&root));
    let endpoint = std::env::var("JECODE_SINGLE_ENDPOINT").unwrap();
    let client = OpenRouter::fixture(endpoint);
    let mut agent = Agent::for_run(
        Box::new(client),
        Tools::new(&project).unwrap(),
        crate::mode::Mode::Full,
        crate::agent::ProcessResume::None,
    );
    agent.set_effort(Effort::High);
    agent.enable_sessions(&home).unwrap();
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    let input = crate::bootstrap::input::read(&mut std::io::stdin().lock()).unwrap();
    let prompt = crate::bootstrap::input::compose(None, Some(input)).unwrap();
    let output_error = std::env::var("JECODE_SINGLE_OUTPUT_ERROR").unwrap() == "true";
    let result = run(
        &mut agent,
        Prompt::new(prompt, vec![]),
        Format::select(
            std::env::var("JECODE_SINGLE_JSON").unwrap() == "true",
            false,
            false,
            false,
        ),
        &mut Output {
            inner: std::io::stdout().lock(),
            fail_once: output_error,
        },
        &mut std::io::stderr().lock(),
    );
    if output_error {
        assert!(result.unwrap_err().contains("fixture output failed"));
    } else {
        result.unwrap();
    }
}
