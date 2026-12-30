//! Provider, model, effort and mode selection shared by command-line
//! runs, resumed conversations and the TUI launch. Run options
//! choose for one conversation; they never change saved defaults.

use crate::agent::{Agent, ResumeOptions};
use crate::backend::{Backend, Services};
use crate::cli::Selection;
use crate::config::{Settings, Store};
use crate::effort::Effort;
use crate::sessions::Document;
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
    resume_with_attachments(
        agent,
        id,
        selection,
        settings,
        store,
        &std::collections::BTreeSet::new(),
    )
}

/// Restore a saved conversation, carrying any draft attachment assets into the
/// target session before switching so a transfer error leaves the current
/// conversation intact.
pub fn resume_with_attachments(
    agent: &mut Agent,
    id: &str,
    selection: &Selection,
    settings: &Settings,
    store: &Store,
    carry_attachments: &std::collections::BTreeSet<String>,
) -> Result<String, String> {
    let current = agent.sessions().ok_or("Session storage is unavailable")?;
    let id = current.store().resolve(id)?;
    let (status, summary) = agent.resume_with_options(&id, |saved, current| {
        let mut options = prepare_resume_options(saved, current, selection, settings, store)?;
        options.carry_attachments = carry_attachments.clone();
        Ok(options)
    })?;
    Ok(match summary {
        Some(summary) => {
            agent.record_local("Run options", &summary);
            format!("{status} {summary}")
        }
        None => status,
    })
}

/// Resolve and validate overrides before recovery can write the target journal.
fn prepare_resume_options(
    saved: &Document,
    current: Option<(&dyn Backend, Services)>,
    selection: &Selection,
    settings: &Settings,
    store: &Store,
) -> Result<ResumeOptions, String> {
    let mut options = ResumeOptions {
        mode: selection.mode,
        ..ResumeOptions::default()
    };
    let mut changes = Vec::new();
    let chooses_model = selection.provider.is_some() || selection.model.is_some();
    match current {
        Some((current, current_services)) if chooses_model || selection.effort.is_some() => {
            let home = store.path().parent().expect("configuration directory");
            let provider = selection
                .provider
                .as_deref()
                .unwrap_or_else(|| current.id());
            let same_provider = provider == current.id();
            let model = match &selection.model {
                Some(model) => model.clone(),
                None if same_provider && (current.has_model() || !chooses_model) => {
                    current.model().to_owned()
                }
                None => provider_model(settings, store, provider)?,
            };
            let same_model = same_provider && model == current.model();
            let effort = selection.effort.unwrap_or(if same_model {
                current.effort()
            } else {
                Effort::Default
            });
            let services = if same_provider {
                current_services
            } else {
                services(settings, home, provider)?
            };
            check_effort(&services, &model, effort)?;
            if chooses_model {
                changes.push(format!(
                    "Model set to {provider} / {model} · {} · was {} / {} · {}",
                    effort.name(),
                    current.id(),
                    current.model(),
                    current.effort().name()
                ));
            } else {
                changes.push(format!(
                    "Effort set to {} · was {}",
                    effort.name(),
                    current.effort().name()
                ));
            }
            options.effort = Some(effort);
            if !same_model || (chooses_model && current.needs_configuration()) {
                options.client = Some(services.create(model)?);
            }
        }
        None if selection.provider.is_some() => {
            // Changing provider resets effort unless this run chooses one.
            let mut replacement = selection.clone();
            replacement.effort.get_or_insert(Effort::Default);
            let client = explicit_backend(settings, store, &replacement)?;
            changes.push(format!(
                "Model set to {} / {} · {} · was {} / {} · {}",
                client.id(),
                client.model(),
                client.effort().name(),
                saved.backend,
                saved.model_label(),
                saved.effort.name()
            ));
            options.client = Some(client);
        }
        _ => {}
    }
    if let Some(mode) = selection.mode {
        let was = saved.current_mode();
        changes.push(format!("Mode set to {} · was {}", mode.name(), was.name()));
    }
    options.summary = (!changes.is_empty()).then(|| changes.join(" · "));
    Ok(options)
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
