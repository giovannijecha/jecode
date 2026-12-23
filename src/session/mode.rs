use crate::{agent::Agent, mode::Mode};
use std::io::Write;

pub(super) fn command(
    agent: &Agent,
    arguments: &str,
    output: &mut impl Write,
) -> Result<(), String> {
    let modes = agent.modes();
    let current = modes.current();
    if arguments.is_empty() {
        writeln!(output, "Mode · this conversation").map_err(|error| error.to_string())?;
        for &mode in Mode::ALL.iter() {
            let marker = if mode == current { " (current)" } else { "" };
            writeln!(output, "  {}{marker} · {}", mode.name(), mode.fact())
                .map_err(|error| error.to_string())?;
        }
        return writeln!(
            output,
            "Default for new conversations: {}\nChoose with /mode inspect or /mode full.",
            modes.default_mode().name()
        )
        .map_err(|error| error.to_string());
    }
    let mode = Mode::parse(&arguments.to_ascii_lowercase()).ok_or("Usage: /mode [inspect|full]")?;
    modes.set(mode)?;
    let mut result = format!(
        "Mode: {} → {} · this conversation",
        current.name(),
        mode.name()
    );
    if mode == Mode::Inspect && current == Mode::Full {
        if agent.processes().active_count() > 0 {
            result.push_str(". Running processes keep Full; use /process to review them.");
        }
        if agent.collaboration().active_process_count() > 0 {
            result.push_str(" Collaborator processes keep Full and are not listed in /process.");
        }
    }
    agent.record_local("/mode", &result);
    writeln!(output, "{result}").map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::Mode;
    use crate::{
        agent::Agent,
        backend::Services,
        config::{Settings, Store},
        session::{SessionConfig, chat},
        test_support::Directory,
        tools::Tools,
    };
    use std::io::Cursor;

    #[test]
    fn mode_is_local_and_new_restores_the_default() {
        let project = Directory::new();
        let home = Directory::new();
        let mut agent = Agent::with_backend(
            Services::fixture("http://127.0.0.1:1/chat/completions")
                .create("fixture/model".into())
                .unwrap(),
            Tools::new(project.path()).unwrap(),
        );
        let mut config = SessionConfig {
            store: Store::new(home.path().to_path_buf()),
            settings: Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap(),
        };
        let mut output = Vec::new();
        let mut status = Vec::new();
        chat(
            &mut agent,
            &mut config,
            &mut Cursor::new(
                "/help\n/mode\n/mode full\n/mode read\n/mode\n/mode inspect\n/mode full\n/permissions\n/new\n/mode\n/exit\n",
            ),
            &mut output,
            &mut status,
            Vec::new(),
        ).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("/mode [inspect|full]"), "{output}");
        assert!(output.contains("Mode: Inspect → Full · this conversation"));
        assert!(output.contains("Mode: Full → Inspect · this conversation"));
        assert_eq!(output.matches("Inspect (current)").count(), 2);
        assert!(output.contains("Full (current)"));
        assert!(output.contains(Mode::Inspect.fact()));
        assert!(output.contains(Mode::Full.fact()));
        assert!(output.contains("Default for new conversations: Inspect"));
        assert!(output.contains("Unknown command."));
        assert!(
            String::from_utf8(status)
                .unwrap()
                .contains("Usage: /mode [inspect|full]")
        );
        assert_eq!(agent.modes().current(), Mode::Inspect);
        assert_eq!(agent.modes().default_mode(), Mode::Inspect);
        assert_eq!(config.settings.default_mode, Mode::Inspect);
        assert!(config.store.load().unwrap().is_none());
    }
}
