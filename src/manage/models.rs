//! `jecode models`: the catalog `/model` and Settings > Model & effort offer,
//! read with the provider's saved credentials. Nothing is saved.

use super::{Context, Report};
use crate::backend::{Model, ModelContext};
use crate::cli::{Failure, Manage, usage};
use crate::config::Settings;
use crate::json::Value;

pub fn run(context: &Context, command: &Manage) -> Result<Report, Failure> {
    let requested = match (command.action, command.operands.as_slice()) {
        ("list", []) => None,
        ("show", [id]) => Some(id),
        _ => return Err(usage("use models list or models show ID")),
    };
    let settings = context.store.load()?.unwrap_or_else(Settings::unconfigured);
    let provider = command
        .value("provider")
        .map_or_else(|| settings.backend_id.clone(), str::to_owned);
    let services = crate::selection::services(&settings, &context.home, &provider)?;
    let catalog = services
        .catalog()
        .map_err(|error| services.redact(&error))?;
    let default =
        (settings.backend_id == provider && settings.has_model()).then(|| settings.model.clone());
    match requested {
        None => {
            let mut text = String::new();
            for model in &catalog {
                text.push_str(&format!(
                    "{}{}  {}\n",
                    model.id,
                    if Some(&model.id) == default.as_ref() {
                        " (default)"
                    } else {
                        ""
                    },
                    prices(model)
                ));
            }
            text.push_str(&format!("{} models from {provider}", catalog.len()));
            Ok(Report::new(
                Value::object([
                    ("provider", Value::string(&provider)),
                    (
                        "models",
                        Value::Array(catalog.iter().map(|model| value(model, &default)).collect()),
                    ),
                ]),
                text,
            ))
        }
        Some(id) => {
            let model = catalog
                .iter()
                .find(|model| &model.id == id)
                .ok_or_else(|| {
                    Failure::Error(format!(
                        "{id} is not in the tool-capable catalog of {provider}; list it with jecode models list --provider {provider}"
                    ))
                })?;
            let efforts = model
                .efforts
                .iter()
                .map(|effort| effort.name())
                .collect::<Vec<_>>()
                .join(", ");
            let mut value = value(model, &default);
            let mut text = format!(
                "{}\nName:     {}\nProvider: {provider}\nEfforts:  {}\nPrices:   {}",
                model.id,
                model.name,
                if efforts.is_empty() {
                    "default"
                } else {
                    &efforts
                },
                prices(model)
            );
            if let Some(window) = services.model_context(id)
                && let Value::Object(fields) = &mut value
            {
                let (context, description) = describe_context(window, settings.auto_compact);
                fields.insert("context".into(), context);
                text.push_str(&description);
            }
            Ok(Report::new(value, text))
        }
    }
}

fn describe_context(window: ModelContext, percent: u8) -> (Value, String) {
    let limits = window.limits;
    let input = limits.input_capacity();
    let threshold = crate::context::threshold(input, percent);
    let number = |tokens: Option<usize>| tokens.map_or(Value::Null, Value::number);
    let shown = |tokens: Option<usize>| tokens.map_or("unknown".into(), |n| n.to_string());
    // Same label column as the model rows above.
    let mut text = format!(
        "\nContext:  default {} · maximum {} · initial {}\nInput:    usable {input} · auto-compact at {threshold} ({percent}%)",
        shown(window.default_window),
        shown(window.max_window),
        limits.context,
    );
    if let Some(output) = limits.output {
        text.push_str(&format!("\nOutput:   maximum {output}"));
    }
    let value = Value::object([
        ("default_window", number(window.default_window)),
        ("max_window", number(window.max_window)),
        ("initial_window", Value::number(limits.context)),
        ("usable_input_tokens", Value::number(input)),
        ("auto_compact_at_tokens", Value::number(threshold)),
        ("max_output_tokens", number(limits.output)),
    ]);
    (value, text)
}

fn prices(model: &Model) -> String {
    match (model.prompt_price, model.completion_price) {
        (Some(input), Some(output)) => format!("${input:.2}/M in · ${output:.2}/M out"),
        _ => "prices not listed".into(),
    }
}

fn value(model: &Model, default: &Option<String>) -> Value {
    let price = |price: Option<f64>| price.map_or(Value::Null, Value::number);
    Value::object([
        ("id", Value::string(&model.id)),
        ("name", Value::string(&model.name)),
        (
            "efforts",
            Value::Array(
                model
                    .efforts
                    .iter()
                    .map(|effort| Value::string(effort.name()))
                    .collect(),
            ),
        ),
        ("input_price_per_million", price(model.prompt_price)),
        ("output_price_per_million", price(model.completion_price)),
        ("default", Value::Bool(Some(&model.id) == default.as_ref())),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;
    use std::fs;

    #[test]
    fn context_report_distinguishes_catalog_windows_from_budgets() {
        use crate::backend::Limits;
        let (account, account_text) = describe_context(
            ModelContext {
                default_window: Some(272_000),
                max_window: Some(872_000),
                limits: Limits::new(872_000, None),
            },
            80,
        );
        let (api, text) = describe_context(
            ModelContext {
                default_window: Some(1_050_000),
                max_window: Some(1_050_000),
                limits: Limits {
                    context: 1_050_000,
                    input: Some(922_000),
                    output: Some(128_000),
                },
            },
            90,
        );
        let tokens = |context: &Value, key| context.get(key).and_then(Value::as_usize);
        assert_eq!(tokens(&account, "default_window"), Some(272_000));
        assert_eq!(tokens(&account, "max_window"), Some(872_000));
        assert_eq!(tokens(&account, "initial_window"), Some(872_000));
        assert_eq!(tokens(&account, "usable_input_tokens"), Some(872_000));
        assert_eq!(tokens(&account, "auto_compact_at_tokens"), Some(697_600));
        assert_eq!(account.get("max_output_tokens"), Some(&Value::Null));
        assert_eq!(tokens(&api, "usable_input_tokens"), Some(922_000));
        assert_eq!(tokens(&api, "auto_compact_at_tokens"), Some(829_800));
        assert_eq!(tokens(&api, "max_output_tokens"), Some(128_000));
        assert_eq!(
            account_text,
            "\nContext:  default 272000 · maximum 872000 · initial 872000\nInput:    usable 872000 · auto-compact at 697600 (80%)"
        );
        assert!(
            text.ends_with(
                "\nInput:    usable 922000 · auto-compact at 829800 (90%)\nOutput:   maximum 128000"
            ),
            "{text}"
        );
    }

    #[test]
    fn unsupported_action_fails_before_credentials_or_configuration_are_needed() {
        let directory = Directory::new();
        let context = Context::at(directory.path());
        let command = Manage {
            family: "models",
            action: "endpoints",
            operands: vec!["fixture/model".into()],
            values: vec![("provider", Some("openrouter".into()))],
        };
        assert!(matches!(run(&context, &command), Err(Failure::Usage(_))));
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
