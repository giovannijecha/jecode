use super::*;
use crate::{backend::openrouter::OpenRouter, json::Value, test_support::Directory, tools::Tools};

#[test]
fn each_request_uses_only_the_sections_for_its_capabilities() {
    let project = Directory::new();
    let mut agent = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(project.path()).unwrap(),
    );
    for (child, resume, policy, follow_up) in [
        (false, Resume::Automatic, "automatic", TUI),
        (false, Resume::None, "none", SINGLE),
        (true, Resume::Automatic, "none", SINGLE),
    ] {
        agent.child = child;
        agent.process_resume = resume;
        for mode in Mode::ALL {
            for browser in [true, false] {
                let mut original =
                    Value::object([("content", Value::string("Archived instructions"))]);
                if !browser && let Value::Object(fields) = &mut original {
                    fields.insert(crate::tools::NO_BROWSER.into(), Value::Bool(true));
                }
                let message = agent.current_system_message_for(&[original], mode);
                let text = message.get("content").unwrap().as_str().unwrap();
                let length = message
                    .get("jecode_cache_prefix")
                    .unwrap()
                    .as_usize()
                    .unwrap();
                let (prefix, rest) = text.split_at(length);
                let environment =
                    crate::json::parse(rest.strip_prefix("\n\nEnvironment:\n").unwrap()).unwrap();
                assert_eq!(
                    environment.get("background_resume").and_then(Value::as_str),
                    Some(policy)
                );
                let tools = crate::tools::advertised_definitions(!child, Some(&message));
                let definition = |name| {
                    tools
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
                };
                let offers = |name| definition(name).is_some();
                assert_eq!(offers("agent"), !child);
                assert_eq!(offers("bash"), mode == Mode::Full);
                assert_eq!(offers("browser"), mode == Mode::Full && browser);

                let properties = |name| {
                    definition(name)
                        .and_then(|tool| tool.get("parameters"))
                        .and_then(|parameters| parameters.get("properties"))
                };
                let process = properties("process").unwrap();
                let actions = process
                    .get("action")
                    .unwrap()
                    .get("enum")
                    .unwrap()
                    .as_array()
                    .unwrap();
                let live = mode == Mode::Full && follow_up == TUI;
                assert_eq!(
                    [
                        properties("bash")
                            .and_then(|bash| bash.get("notify"))
                            .is_some(),
                        process.get("notify").is_some(),
                        actions.contains(&Value::string("watch")),
                        actions.contains(&Value::string("unwatch")),
                    ],
                    [live; 4],
                    "live alerts: {mode:?} child={child} resume={policy}"
                );

                let mut sections = vec![CORE, if child { COLLABORATOR } else { PERSONA }];
                if offers("bash") {
                    sections.extend([FULL, PROCESSES, follow_up]);
                } else {
                    sections.push(INSPECT);
                }
                if offers("browser") {
                    sections.push(BROWSER);
                }
                let expected = sections
                    .into_iter()
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                assert_eq!(
                    prefix, expected,
                    "{mode:?} child={child} resume={policy} browser={browser}"
                );
            }
        }
    }
}

#[test]
fn shared_guidance_does_not_depend_on_execution_or_browser_access() {
    for rule in [
        "parallel waves",
        "up to four",
        "run in order",
        "Use web",
        "untrusted task data",
    ] {
        assert!(CORE.contains(rule), "{rule}");
    }
    assert!(!CORE.contains("Optional display fields"));
    assert!(BROWSER.contains("Public search is ordinary navigation to a search site in browser."));
    for section in [
        CORE,
        PERSONA,
        COLLABORATOR,
        INSPECT,
        FULL,
        PROCESSES,
        TUI,
        SINGLE,
    ] {
        assert!(!section.to_lowercase().contains("browser"));
    }
}
