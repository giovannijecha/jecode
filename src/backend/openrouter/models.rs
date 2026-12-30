use super::{Api, Failure, Limits, OpenRouter, validate_model};
use crate::backend::Model;
use crate::effort::Effort;
use crate::json::Value;

impl OpenRouter {
    pub fn limits(&mut self) -> Result<Option<Limits>, Failure> {
        if let Some(limits) = self.limits {
            return Ok(limits);
        }
        let value = self.api.send(
            "GET",
            &format!(
                "/models?supported_parameters=tools&q={}&limit=10",
                crate::auth::oauth::encode_component(&self.model)
            ),
            None,
        )?;
        let data = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or("OpenRouter returned an invalid model catalog")?;
        let model = data
            .iter()
            .find(|model| model.get("id").and_then(Value::as_str) == Some(&self.model));
        self.efforts = model.map(efforts);
        self.inputs = model
            .and_then(|model| model.get("architecture"))
            .and_then(|architecture| architecture.get("input_modalities"))
            .and_then(Value::as_array)
            .map(|inputs| {
                inputs
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        let limits = model.and_then(|model| {
            let context = model
                .get("context_length")
                .and_then(Value::as_usize)
                .filter(|tokens| *tokens > 0)?;
            let output = model
                .get("top_provider")
                .and_then(|provider| provider.get("max_completion_tokens"))
                .and_then(Value::as_usize)
                .filter(|tokens| *tokens > 0);
            Some(Limits::new(context, output))
        });
        self.limits = Some(limits);
        Ok(limits)
    }

    /// Limits already read for this model, without contacting the catalog.
    pub fn known_limits(&self) -> Option<Limits> {
        self.limits.flatten()
    }

    #[cfg(test)]
    pub fn fixture_limits(&mut self, context: usize, output: Option<usize>) {
        self.limits = Some(Some(Limits::new(context, output)));
    }

    /// A catalog entry without a context length.
    #[cfg(test)]
    pub fn fixture_unknown_limits(&mut self) {
        self.limits = Some(None);
    }
}

impl Api {
    pub fn models(&self, query: &str) -> Result<Vec<Model>, String> {
        let path = format!(
            "/models?supported_parameters=tools&q={}&limit=10",
            crate::auth::oauth::encode_component(query)
        );
        let value = self.request("GET", &path, None)?;
        parse_models(value, 10)
    }

    pub fn catalog(&self) -> Result<Vec<Model>, String> {
        parse_models(
            self.request("GET", "/models?supported_parameters=tools", None)?,
            usize::MAX,
        )
    }
}

fn parse_models(value: Value, limit: usize) -> Result<Vec<Model>, String> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("OpenRouter returned an invalid model catalog")?;
    let mut models = Vec::new();
    for model in data {
        let Some(id) = model.get("id").and_then(Value::as_str) else {
            continue;
        };
        if validate_model(id).is_err() || models.iter().any(|model: &Model| model.id == id) {
            continue;
        }
        let supports_tools = model
            .get("supported_parameters")
            .and_then(Value::as_array)
            .is_some_and(|parameters| {
                parameters
                    .iter()
                    .any(|parameter| parameter.as_str() == Some("tools"))
            });
        if !supports_tools {
            continue;
        }
        let name = model.get("name").and_then(Value::as_str).unwrap_or(id);
        let pricing = model.get("pricing");
        models.push(Model {
            id: id.into(),
            name: name.into(),
            prompt_price: pricing.and_then(|pricing| price(pricing.get("prompt"))),
            completion_price: pricing.and_then(|pricing| price(pricing.get("completion"))),
            efforts: efforts(model),
        });
        if models.len() == limit {
            break;
        }
    }
    Ok(models)
}

pub(super) fn efforts(model: &Value) -> Vec<Effort> {
    let mut result = vec![Effort::Default];
    let Some(reasoning) = model.get("reasoning") else {
        return result;
    };
    let mandatory = reasoning.get("mandatory") == Some(&Value::Bool(true));
    match reasoning.get("supported_efforts") {
        Some(Value::Array(values)) => {
            for value in values {
                if let Some(value) = value.as_str()
                    && let Ok(effort) = Effort::parse(value)
                    && !(result.contains(&effort) || mandatory && effort == Effort::None)
                {
                    result.push(effort);
                }
            }
        }
        Some(Value::Null) => result.extend(
            Effort::LEVELS
                .into_iter()
                .filter(|effort| !mandatory || *effort != Effort::None),
        ),
        _ => {}
    }
    result
}

fn price(value: Option<&Value>) -> Option<f64> {
    let value = value?.as_str()?.parse::<f64>().ok()? * 1_000_000.0;
    (value.is_finite() && value >= 0.0).then_some(value)
}

#[cfg(test)]
mod capacity_tests;
#[cfg(test)]
mod tests;
