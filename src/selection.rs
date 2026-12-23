//! Provider, model, effort and mode selection shared by command-line
//! runs, resumed conversations, plain chat and the TUI launch. Run options
//! choose for one conversation; they never change saved defaults.

use crate::agent::Agent;
use crate::backend::{Backend, Services};
use crate::cli::Selection;
use crate::config::{Settings, Store};
use crate::effort::Effort;
use std::path::Path;

/// Refuses a level the model's catalog does not list where the provider
/// validates effort; `/effort NAME`, `--effort` and saved defaults share this.
pub fn check_effort(services: &Services, model: &str, effort: Effort) -> Result<(), String> {
    if effort == Effort::Default || !services.validates_effort() {
        return Ok(());
    }
    let catalog = services.catalog()?;
    let entry = catalog
        .iter()
        .find(|entry| entry.id == model)
        .ok_or_else(|| format!("{model} is not available in the tool-capable catalog"))?;
    if entry.efforts.contains(&effort) {
        Ok(())
    } else {
        Err(format!("{model} does not support effort {}", effort.name()))
    }
}

/// The provider's model when only the provider is chosen: the saved default
/// when it is that provider, otherwise the provider's last saved model.
pub fn provider_model(
    settings: &Settings,
    store: &Store,
    provider: &str,
) -> Result<String, String> {
    if provider == settings.backend_id && settings.has_model() {
        return Ok(settings.model.clone());
    }
    store.previous_model(provider)?.ok_or_else(|| {
        format!("No model is saved for {provider}; choose one with --model ID (see jecode models list --provider {provider})")
    })
}

/// The provider's services, never another provider's: an explicit choice
/// does not fall back to a different billing or account route.
pub fn services(settings: &Settings, home: &Path, provider: &str) -> Result<Services, String> {
    settings.service_status(home, provider).map_err(|error| {
        if error.settings.is_none() {
            return error.diagnostic;
        }
        let info = crate::backend::info(provider);
        let hint = if info.is_some_and(|info| info.uses_api_key()) {
            format!("save a key with jecode providers login {provider}")
        } else {
            format!("sign in with jecode providers login {provider}")
        };
        format!("{}; {hint}", error.diagnostic)
    })
}

/// The selection for a new conversation, from run options over saved defaults.
pub struct Chosen {
    pub provider: String,
    pub model: String,
    pub effort: Effort,
}

pub fn for_new(
    settings: &Settings,
    store: &Store,
    selection: &Selection,
) -> Result<Chosen, String> {
    let provider = selection
        .provider
        .clone()
        .unwrap_or_else(|| settings.backend_id.clone());
    let model = match &selection.model {
        Some(model) => model.clone(),
        None => provider_model(settings, store, &provider)?,
    };
    let effort = selection.effort.unwrap_or(
        if provider == settings.backend_id && model == settings.model {
            settings.effort
        } else {
            Effort::Default
        },
    );
    Ok(Chosen {
        provider,
        model,
        effort,
    })
}

/// Build the explicitly selected backend without touching saved defaults.
pub fn explicit_backend(
    settings: &Settings,
    store: &Store,
    selection: &Selection,
) -> Result<Box<dyn Backend>, String> {
    let chosen = for_new(settings, store, selection)?;
    let home = store.path().parent().expect("configuration directory");
    let services = services(settings, home, &chosen.provider)?;
    if selection.effort.is_some() {
        check_effort(&services, &chosen.model, chosen.effort)?;
    }
    let mut client = services.create(chosen.model)?;
    client.set_effort(chosen.effort);
    Ok(client)
}

/// Restore a saved conversation and apply launch options before its UI or next
/// turn starts. An explicit provider can replace unavailable saved credentials.
pub fn resume(
    agent: &mut Agent,
    id: &str,
    selection: &Selection,
    settings: &Settings,
    store: &Store,
) -> Result<String, String> {
    let current = agent.sessions().ok_or("Session storage is unavailable")?;
    let id = current.store().resolve(id)?;
    let replacement = if selection.provider.is_some() {
        let saved = current.store().read(&id)?;
        if let Some(model) = saved
            .model
            .as_ref()
            .filter(|_| !agent.has_backend(&saved.backend))
        {
            let was = format!("{} / {model} · {}", saved.backend, saved.effort.name());
            let mut prepared = selection.clone();
            // Changing provider resets effort unless this run chooses one.
            prepared.effort.get_or_insert(Effort::Default);
            Some((explicit_backend(settings, store, &prepared)?, was))
        } else {
            None
        }
    } else {
        None
    };
    let (replacement, replaced) = replacement.unzip();
    let status = agent.resume_with_backend(&id, replacement)?;
    let summary = apply(agent, selection, settings, store, replaced)?;
    Ok(match summary {
        Some(summary) => format!("{status} {summary}"),
        None => status,
    })
}

/// Applies run options to an open conversation, typically a resumed one. Its
/// own provider, model, effort and mode stay unless an option names them.
/// Returns a description of the change for the conversation record.
/// `replaced` describes the saved selection that a prepared replacement
/// backend took over; that backend was validated when it was built.
fn apply(
    agent: &mut Agent,
    selection: &Selection,
    settings: &Settings,
    store: &Store,
    replaced: Option<String>,
) -> Result<Option<String>, String> {
    if selection.is_empty() {
        return Ok(None);
    }
    let home = store.path().parent().expect("configuration directory");
    let prepared_replacement = replaced.is_some();
    let previous = replaced.unwrap_or_else(|| {
        format!(
            "{} / {} · {}",
            agent.backend_id(),
            agent.model(),
            agent.effort().name()
        )
    });
    let mut changes = Vec::new();
    if selection.provider.is_some() || selection.model.is_some() {
        let provider = selection
            .provider
            .clone()
            .unwrap_or_else(|| agent.backend_id().to_owned());
        let same_provider = provider == agent.backend_id();
        let model = match &selection.model {
            Some(model) => model.clone(),
            None if same_provider => agent.model().to_owned(),
            None => provider_model(settings, store, &provider)?,
        };
        let effort = selection
            .effort
            .unwrap_or(if same_provider && model == agent.model() {
                agent.effort()
            } else {
                Effort::Default
            });
        let services = if same_provider {
            agent.services()
        } else {
            services(settings, home, &provider)?
        };
        if !prepared_replacement {
            check_effort(&services, &model, effort)?;
        }
        if same_provider {
            agent.set_model(model)?;
            agent.set_effort(effort);
        } else {
            let mut client = services.create(model)?;
            client.set_effort(effort);
            agent.register_backend(services);
            agent.replace_backend(client)?;
        }
        changes.push(format!(
            "Model set to {} / {} · {} · was {previous}",
            agent.backend_id(),
            agent.model(),
            agent.effort().name()
        ));
    } else if let Some(effort) = selection.effort {
        check_effort(&agent.services(), agent.model(), effort)?;
        let was = agent.effort();
        agent.set_effort(effort);
        changes.push(format!(
            "Effort set to {} · was {}",
            effort.name(),
            was.name()
        ));
    }
    if let Some(mode) = selection.mode {
        let was = agent.modes().current();
        agent.modes().set(mode)?;
        changes.push(format!("Mode set to {} · was {}", mode.name(), was.name()));
    }
    let summary = changes.join(" · ");
    agent.record_local("Run options", &summary);
    Ok(Some(summary))
}

/// The most recent saved conversation of `directory`, read without opening it.
pub fn last_session(home: &Path, directory: &Path) -> Result<String, String> {
    crate::sessions::Store::new(home.to_path_buf(), directory)?
        .list()?
        .sessions
        .first()
        .map(|session| session.id.clone())
        .ok_or_else(|| "No saved conversations in this folder; start one with jecode".into())
}

#[cfg(test)]
mod tests;
