use super::{Prompter, answer};
use crate::backend::{Model, Services};
use crate::config::validate_model;
use crate::effort::Effort;

pub fn choose_model(
    services: &Services,
    current: Option<&str>,
    ui: &mut impl Prompter,
) -> Result<Option<String>, String> {
    Ok(select(services, current, ui)?.map(|(model, _)| model))
}

/// First setup chooses the effort from the search result itself. Keeping a
/// saved selection or entering an exact ID never requires another request.
pub(super) fn defaults(
    services: &Services,
    current: Option<&str>,
    initial: bool,
    ui: &mut impl Prompter,
) -> Result<Option<(String, Effort)>, String> {
    if initial {
        ui.message("3/5 · Model")?;
    }
    let Some((id, levels)) = select(services, current, ui)? else {
        return Ok(None);
    };
    if !initial {
        return Ok(Some((id, Effort::Default)));
    }
    ui.message("4/5 · Effort")?;
    for (index, effort) in levels.iter().enumerate() {
        ui.message(&format!("{}. {}", index + 1, effort.name()))?;
    }
    loop {
        let Some(value) =
            answer(ui.input("Choose effort (Enter uses default; /cancel leaves unchanged): ")?)
        else {
            return Ok(None);
        };
        if value.is_empty() {
            return Ok(Some((id, Effort::Default)));
        }
        if let Some(level) = value
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| levels.get(n))
            .copied()
            .or_else(|| {
                levels
                    .iter()
                    .copied()
                    .find(|level| value.eq_ignore_ascii_case(level.name()))
            })
        {
            return Ok(Some((id, level)));
        }
        ui.message("Choose a displayed effort level.")?;
    }
}

fn select(
    services: &Services,
    current: Option<&str>,
    ui: &mut impl Prompter,
) -> Result<Option<(String, Vec<Effort>)>, String> {
    if let Some(model) = current {
        ui.message(&services.redact(&format!("Current model: {model}. Enter keeps it.")))?;
    }
    ui.message("Search models by name. Use =model-id to enter an ID directly.")?;
    loop {
        let Some(query) = answer(ui.input("Model search: ")?) else {
            return Ok(None);
        };
        if query.is_empty() {
            if let Some(model) = current {
                return Ok(Some((model.into(), vec![Effort::Default])));
            }
            ui.message("Enter a model name to search.")?;
            continue;
        }
        if let Some(id) = query.strip_prefix('=') {
            match validate_model(id) {
                Ok(()) => return Ok(Some((id.into(), vec![Effort::Default]))),
                Err(error) => {
                    ui.message(&error)?;
                    continue;
                }
            }
        }
        ui.message("Searching models...")?;
        let models = match services.models(&query) {
            Ok(models) => models,
            Err(error) => {
                ui.message(
                    &services.redact(&format!("{error}\nRetry the search or enter =model-id.")),
                )?;
                continue;
            }
        };
        if models.is_empty() {
            ui.message("No models matched. Try a different name.")?;
            continue;
        }
        for (index, model) in models.iter().enumerate() {
            ui.message(&services.redact(&format!(
                "{}. {} ({}){}",
                index + 1,
                clean(&model.name),
                clean(&model.id),
                pricing(model)
            )))?;
        }
        loop {
            let Some(selection) = answer(ui.input("Choose a number (Enter searches again): ")?)
            else {
                return Ok(None);
            };
            if selection.is_empty() {
                break;
            }
            if let Ok(number) = selection.parse::<usize>()
                && let Some(model) = number.checked_sub(1).and_then(|index| models.get(index))
            {
                return Ok(Some((model.id.clone(), model.efforts.clone())));
            }
            ui.message("Choose one of the displayed numbers, or Enter to search again.")?;
        }
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect()
}

fn pricing(model: &Model) -> String {
    match (model.prompt_price, model.completion_price) {
        (Some(input), Some(output)) => {
            format!(" - ${input:.2} input / ${output:.2} output per 1M tokens")
        }
        _ => String::new(),
    }
}
