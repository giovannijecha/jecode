use crate::agent::{Agent, ProcessResume};
use crate::attachments::Prompt;
use crate::cli::{Failure, Resume, Run, Selection, Start, usage};
use crate::config::{self, Settings, Store};
use crate::session::SessionConfig;
use crate::{setup, tools::Tools};
use std::io::{self, IsTerminal};
use std::path::Path;

mod input;
mod jsonl;
mod single;
mod startup;

pub fn configure() -> Result<(), String> {
    require_terminal()?;
    let store = Store::discover()?;
    let settings = store.load()?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    setup::configure(
        &store,
        settings.as_ref(),
        &mut setup::Terminal::new(&mut input, &mut output),
    )?;
    Ok(())
}

struct Terminals {
    stdin: bool,
    stdout: bool,
    stderr: bool,
}

impl Terminals {
    // Setup must not wait for an answer to a prompt sent to a file or pipe.
    fn interactive(&self, json: bool) -> bool {
        self.stdin && self.stdout && !json
    }

    fn single_format(&self, json: bool) -> single::Format {
        if json {
            single::Format::Json
        } else if self.interactive(json) && self.stderr {
            single::Format::Terminal
        } else {
            single::Format::Text
        }
    }
}

/// Opens the TUI. A prompt argument, piped stdin or
/// `--json` instead run a single headless turn.
pub fn run(run: Run) -> Result<(), Failure> {
    let terminals = Terminals {
        stdin: io::stdin().is_terminal(),
        stdout: io::stdout().is_terminal(),
        stderr: io::stderr().is_terminal(),
    };
    let single = run.prompt.is_some() || !terminals.stdin || run.json;
    if run.json && run.prompt.is_none() && terminals.stdin {
        return Err(usage(
            "--json needs a PROMPT or piped stdin: it prints one run as JSON Lines",
        ));
    }
    if run.start == Start::Resume(Resume::Pick) && single {
        return Err(usage(
            "choosing a conversation needs interactive input; supply SESSION_ID or --last",
        ));
    }
    let tui = !single;
    let interactive = terminals.interactive(run.json);
    if tui && !terminals.stdout {
        return Err(usage(
            "The TUI needs terminal output. Supply a prompt or pipe a task to jecode.",
        ));
    }
    let store = Store::discover()?;
    let explicit_provider = run.selection.provider.is_some();
    let (environment_key, environment_model) = if run
        .selection
        .provider
        .as_deref()
        .is_some_and(|id| id != "openrouter")
    {
        // OpenRouter environment settings cannot configure another route.
        (None, None)
    } else {
        let key = std::env::var("OPENROUTER_API_KEY").ok();
        let model = std::env::var("OPENROUTER_MODEL")
            .ok()
            .or_else(|| key.as_ref().and(run.selection.model.clone()));
        (key, model)
    };
    let settings = resolve_settings(&store, environment_key, environment_model);
    let settings = match settings {
        Ok(settings) => settings,
        // A partial legacy environment should not obstruct a normal first launch.
        Err(error) if interactive && store.load()?.is_none() => {
            eprintln!("{error}");
            None
        }
        Err(error) => return Err(error.into()),
    };
    let settings = if (tui || explicit_provider) && settings.is_none() {
        Some(Settings::unconfigured())
    } else {
        settings
    };
    if settings.is_none() && !interactive {
        return Err(
            "Jecode is not configured. Run jecode setup in a terminal, then retry your task."
                .into(),
        );
    }
    // Read and check piped input before any conversation is created.
    let message = if single {
        let data = if terminals.stdin {
            None
        } else {
            Some(input::read(&mut io::stdin().lock())?)
        };
        input::compose(run.prompt.clone(), data)?
    } else {
        String::new()
    };
    let directory = std::env::current_dir().map_err(|error| error.to_string())?;
    let tools = Tools::new(&directory)?;
    let mut output = io::stdout().lock();
    let mut status = io::stderr().lock();
    let mut input = io::stdin().lock();
    let needs_setup = settings.as_ref().is_none_or(|settings| {
        single
            && interactive
            && !explicit_provider
            && startup::needs_setup(&store, settings, &run.start)
    });
    let settings = if needs_setup {
        let Some(settings) = setup::configure(
            &store,
            settings.as_ref(),
            &mut setup::Terminal::new(&mut input, &mut output),
        )?
        else {
            return Ok(());
        };
        settings
    } else {
        settings.unwrap()
    };
    let config_home = store.path().parent().expect("configuration directory");
    let resume = match &run.start {
        Start::Resume(Resume::Pick) => Some(None),
        Start::Resume(Resume::Last) => Some(Some(crate::selection::last_session(
            config_home,
            &directory,
        )?)),
        Start::Resume(Resume::Id(id)) => Some(Some(id.clone())),
        Start::New => None,
    };
    // A resumed conversation keeps its own selection; run options apply to it
    // after it opens. A new one starts from them.
    let new_selection = if resume.is_none() {
        run.selection.clone()
    } else {
        Selection::default()
    };
    // A resumed conversation replaces this client with its own, so an
    // unavailable default provider only matters for a new conversation.
    let (client, notice) =
        startup::client(&store, &settings, &new_selection, tui || resume.is_some())?;
    // A resumed session brings its own provider. Do not mask its recovery
    // notice with a warning about the unrelated default connection.
    let notice = notice.filter(|_| resume.is_none());
    let process_resume = if single {
        ProcessResume::None
    } else {
        ProcessResume::Automatic
    };
    let mut agent = Agent::for_run(
        client,
        tools,
        new_selection.mode.unwrap_or(settings.default_mode),
        process_resume,
    );
    let account_mask = crate::auth::AccountMask::new(config_home, &mut status)?;
    let credentials = account_mask.redactor();
    settings.register_secrets(&credentials);
    credentials.register_environment();
    agent.use_account_mask(account_mask);
    for services in settings.configured_services(config_home) {
        agent.register_backend(services);
    }
    agent.set_auto_compact(settings.auto_compact);
    agent.set_cache_retention(settings.cache_retention);
    if let Err(error) = std::fs::create_dir_all(config_home.join("skills")) {
        // The optional library must not prevent ordinary work. Its scan also
        // reports unreadable or malformed entries in the catalog.
        eprintln!("Could not create personal skills library: {error}");
    }
    startup::bind(&mut agent, config_home, &settings, &new_selection)?;
    let attach_paths: Vec<_> = run
        .attachments
        .iter()
        .map(|path| crate::attachments::paths::argument(path, &directory))
        .collect();
    if single {
        if let Some(Some(id)) = &resume {
            crate::selection::resume(&mut agent, id, &run.selection, &settings, &store)?;
        }
        let attachments = agent.import_attachments(&attach_paths)?;
        let imported_ids: Vec<String> = attachments.iter().map(|item| item.id.clone()).collect();
        let prompt = Prompt::new(message, attachments);
        let result = single::run(
            &mut agent,
            prompt,
            terminals.single_format(run.json),
            &mut output,
            &mut status,
        );
        if result.is_err() {
            agent.discard_unreferenced_attachments(&imported_ids);
        }
        return Ok(result?);
    }
    let attachments = agent.import_attachments(&attach_paths)?;
    let rollback = (!attachments.is_empty()).then(|| {
        let ids: Vec<String> = attachments.iter().map(|item| item.id.clone()).collect();
        let session = agent
            .sessions()
            .map(|handle| handle.store().session_directory(&handle.id()));
        let pool = agent.attachments_pool();
        (pool, session, ids)
    });
    drop(input);
    drop(output);
    drop(status);
    let result = crate::tui::launch(
        agent,
        SessionConfig { store, settings },
        resume,
        Prompt::new(String::new(), attachments),
        notice,
        run.selection,
    );
    if result.is_err()
        && let Some((Some(pool), session, ids)) = rollback
    {
        crate::agent::cleanup_unreferenced_attachments(&pool, session.as_deref(), &ids);
    }
    Ok(result?)
}

fn require_terminal() -> Result<(), String> {
    if !io::stdin().is_terminal() {
        return Err(
            "Setup needs interactive terminal input. Run jecode setup directly in your terminal."
                .into(),
        );
    }
    Ok(())
}

fn resolve_settings(
    store: &Store,
    key: Option<String>,
    model: Option<String>,
) -> Result<Option<Settings>, String> {
    match store.load()? {
        Some(settings) => Ok(Some(settings)),
        None => config::environment_settings(key, model),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;
    use std::fs;

    #[test]
    fn setup_needs_visible_prompts_and_resume_hints_also_need_terminal_stderr() {
        use single::Format;
        let tty = Terminals {
            stdin: true,
            stdout: true,
            stderr: true,
        };
        assert!(tty.interactive(false));
        assert_eq!(tty.single_format(false), Format::Terminal);
        assert!(!tty.interactive(true));
        assert_eq!(tty.single_format(true), Format::Json);
        for redirected in [
            Terminals {
                stdin: false,
                ..tty
            },
            Terminals {
                stdout: false,
                ..tty
            },
        ] {
            assert!(!redirected.interactive(false));
            assert_eq!(redirected.single_format(false), Format::Text);
        }
        let log = Terminals {
            stderr: false,
            ..tty
        };
        assert!(log.interactive(false));
        assert_eq!(log.single_format(false), Format::Text);
    }

    #[test]
    fn saved_settings_win_over_environment_and_invalid_files_do_not_fall_back() {
        let directory = Directory::new();
        let store = Store::new(directory.path().to_path_buf());
        let settings =
            Settings::new("isolated-fixture-key".into(), "fixture/saved".into()).unwrap();
        store.save(&settings).unwrap();
        let resolved = resolve_settings(
            &store,
            Some("stale-fixture-key".into()),
            Some("fixture/old".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved.api_key, settings.api_key);
        assert_eq!(resolved.model, "fixture/saved");
        fs::write(store.path(), "{broken").unwrap();
        assert!(
            resolve_settings(
                &store,
                Some("stale-fixture-key".into()),
                Some("fixture/old".into())
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(store.path()).unwrap(), "{broken");

        let retired = r#"{"selection":{"backend":"openrouter","model":"fixture/saved"},"backends":{"openrouter":{"api_key":"isolated-fixture-key"}},"openrouter":{"api_key":"retired-fixture-key"}}"#;
        fs::write(store.path(), retired).unwrap();
        let error = resolve_settings(
            &store,
            Some("stale-fixture-key".into()),
            Some("fixture/old".into()),
        )
        .err()
        .unwrap();
        assert!(error.contains("Unsupported root openrouter settings"));
        assert!(!error.contains("retired-fixture-key"));
        assert_eq!(fs::read_to_string(store.path()).unwrap(), retired);
    }

    #[test]
    fn openrouter_startup_reports_corrupt_inactive_account_and_keeps_valid_redaction() {
        let directory = Directory::new();
        let home = directory.path();
        let settings =
            Settings::new("isolated-fixture-key".into(), "fixture/model".into()).unwrap();
        assert!(settings.services(home, "openrouter").is_ok());
        crate::auth::openai::Store::fixture_account(home.to_path_buf(), "valid-access-token")
            .unwrap();
        fs::write(home.join("accounts/openai/account-bad.json"), "{broken").unwrap();
        let mut status = Vec::new();
        let redactor = crate::auth::account_redactor(home, &mut status).unwrap();
        assert_eq!(redactor.text("valid-access-token"), "[redacted]");
        assert!(
            String::from_utf8(status)
                .unwrap()
                .contains("Skipped 1 invalid OpenAI account")
        );
    }

    #[test]
    fn startup_masks_both_subscription_providers_when_openrouter_is_selected() {
        let directory = Directory::new();
        let home = directory.path();
        crate::auth::openai::Store::fixture_account(home.to_path_buf(), "isolated-chatgpt-token")
            .unwrap();
        crate::auth::anthropic::Store::fixture_account(home.to_path_buf(), "isolated-claude-token")
            .unwrap();
        let redactor = crate::auth::account_redactor(home, &mut Vec::new()).unwrap();
        assert_eq!(
            redactor.text("isolated-chatgpt-token isolated-claude-token"),
            "[redacted] [redacted]"
        );
    }

    #[test]
    fn an_explicit_account_route_needs_no_saved_default() {
        let directory = Directory::new();
        let home = directory.path();
        crate::auth::openai::Store::fixture_account(home.to_path_buf(), "isolated-account-token")
            .unwrap();
        let store = Store::new(home.to_path_buf());
        let selection = Selection {
            provider: Some("openai".into()),
            model: Some("fixture/model".into()),
            ..Selection::default()
        };
        let (backend, notice) =
            startup::client(&store, &Settings::unconfigured(), &selection, false).unwrap();
        assert_eq!((backend.id(), backend.model()), ("openai", "fixture/model"));
        assert!(notice.is_none());
        assert!(!store.path().exists());
    }
}
