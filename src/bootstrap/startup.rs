use super::*;
use crate::{
    backend::{Backend, unconfigured},
    tui::StartupNotice,
};

const SETUP_REQUIRED: &str = "Jecode needs provider credentials and a default model. \
                              Run jecode setup in a terminal, then retry your task.";

pub(super) fn needs_setup(store: &Store, settings: &Settings, start: &Start) -> bool {
    // Resume resolves the saved provider, not the default for new conversations.
    if matches!(start, Start::Resume(_)) {
        return false;
    }
    !settings.has_model()
        || settings
            .service_status(
                store.path().parent().expect("configuration directory"),
                &settings.backend_id,
            )
            .is_err_and(|error| error.settings.is_some())
}

/// Bind the new session to its saved default before applying a run override.
/// For resume, new_selection is empty; selection::resume applies the actual
/// override only after the saved session is bound.
pub(super) fn bind(
    agent: &mut Agent,
    home: &Path,
    settings: &Settings,
    new_selection: &Selection,
) -> Result<(), String> {
    agent.modes().set_default(settings.default_mode);
    agent.enable_sessions(home)?;
    if let Some(mode) = new_selection.mode {
        agent.modes().set(mode)?;
    }
    Ok(())
}

/// `lenient` is true for the TUI, which reports an unavailable default
/// provider in a notice, and for a resume, whose conversation brings its own.
pub(super) fn client(
    store: &Store,
    settings: &Settings,
    selection: &Selection,
    lenient: bool,
) -> Result<(Box<dyn Backend>, Option<StartupNotice>), String> {
    let home = store.path().parent().expect("configuration directory");
    // An explicit provider is used as chosen or the run stops: its billing
    // or account route is never swapped for another configured provider.
    if selection.provider.is_some() {
        return Ok((
            crate::selection::explicit_backend(settings, store, selection)?,
            None,
        ));
    }
    if !lenient && !settings.has_model() {
        return Err(SETUP_REQUIRED.into());
    }
    let model_override = selection.model.clone();
    let model = model_override
        .clone()
        .or_else(|| settings.has_model().then(|| settings.model.clone()));
    let unavailable = match settings.service_status(home, &settings.backend_id) {
        Ok(services) => {
            if let Some(model) = model {
                let effort = selection.effort.unwrap_or(if model == settings.model {
                    settings.effort
                } else {
                    crate::effort::Effort::Default
                });
                if selection.effort.is_some() {
                    crate::selection::check_effort(&services, &model, effort)?;
                }
                let mut client = services.create(model)?;
                client.set_effort(effort);
                return Ok((client, None));
            }
            let text = "No model · Choose a model to finish configuration".to_string();
            return Ok((
                unconfigured::client(services.id(), None, Some(services), text.clone()),
                Some(StartupNotice {
                    text,
                    action: ("/model", "choose model"),
                }),
            ));
        }
        Err(error) if !lenient => {
            return Err(if error.settings.is_some() {
                SETUP_REQUIRED.into()
            } else {
                error.diagnostic
            });
        }
        Err(error) => error,
    };
    let cause = &unavailable.diagnostic;
    if let Some(services) = settings.configured_services(home).into_iter().next() {
        let id = services.id();
        let name = crate::backend::available()
            .iter()
            .find(|info| info.id == id)
            .map_or(id, |info| info.name);
        let mut text =
            format!("Default provider unavailable · {cause} · Using {name} for this conversation");
        if model_override.is_some() || selection.effort.is_some() {
            text.push_str(" · run options skipped for the fallback provider");
        }
        if let Some(model) = store.previous_model(id)? {
            let client = services.create(model)?;
            return Ok((
                client,
                Some(StartupNotice {
                    text,
                    action: ("jecode providers", "manage providers"),
                }),
            ));
        }
        text.push_str(" · Choose a model");
        let client = unconfigured::client(id, None, Some(services), text.clone());
        return Ok((
            client,
            Some(StartupNotice {
                text,
                action: ("/model", "choose model"),
            }),
        ));
    }
    let text = if !settings.has_model()
        && settings.credentials.is_empty()
        && unavailable.settings.is_some()
    {
        "No configured provider".into()
    } else {
        format!("No configured provider · {cause}")
    };
    Ok((
        unconfigured::client(&settings.backend_id, model, None, text.clone()),
        Some(StartupNotice {
            text,
            action: ("jecode setup", "configure provider"),
        }),
    ))
}

#[cfg(test)]
mod tests;
