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
        (false, Resume::OnInput, "on_input", PLAIN),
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
                assert_eq!(prefix, agent.native_prompt(mode, browser));
                assert!(!prefix.contains("Archived instructions"));
                let full = mode == Mode::Full;
                for (section, expected) in [
                    (CORE, true),
                    (PERSONA, !child),
                    (COLLABORATOR, child),
                    (FULL, full),
                    (INSPECT, !full),
                    (PROCESSES, full),
                    (BROWSER, full && browser),
                    (TUI, full && follow_up == TUI),
                    (PLAIN, full && follow_up == PLAIN),
                    (SINGLE, full && follow_up == SINGLE),
                ] {
                    assert_eq!(
                        prefix.matches(section.trim()).count(),
                        usize::from(expected),
                        "{mode:?} child={child} resume={policy} browser={browser}: {}",
                        section.lines().next().unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn shared_guidance_does_not_depend_on_execution_or_browser_access() {
    for rule in [
        "parallel:true",
        "parallel:false",
        "up to four",
        "work label",
        "description",
        "steps for ordered calls",
        "Use web",
        "untrusted task data",
    ] {
        assert!(CORE.contains(rule), "{rule}");
    }
    assert_eq!(CORE.matches("Optional display fields").count(), 1);
    assert!(BROWSER.contains("Public search is ordinary navigation to a search site in browser."));
    for section in [
        CORE,
        PERSONA,
        COLLABORATOR,
        INSPECT,
        FULL,
        PROCESSES,
        TUI,
        PLAIN,
        SINGLE,
    ] {
        assert!(!section.to_lowercase().contains("browser"));
    }
}
