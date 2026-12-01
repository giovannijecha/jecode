//! Model catalogs for ChatGPT accounts and direct OpenAI API connections.

use crate::backend::{Limits, Model, ModelContext, validate_model};
use crate::effort::Effort;
use crate::json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Catalog {
    pub models: Vec<Model>,
    pub windows: BTreeMap<String, ModelContext>,
}

pub(super) fn parse(response: &Value) -> Result<Catalog, String> {
    let rows = response
        .get("models")
        .and_then(Value::as_array)
        .ok_or("OpenAI returned an invalid ChatGPT model catalog")?;
    let mut models = Vec::new();
    let mut windows = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        if row.get("visibility").and_then(Value::as_str) != Some("list") {
            continue;
        }
        let Some(slug) = row.get("slug").and_then(Value::as_str) else {
            continue;
        };
        if validate_model(slug).is_err() || !seen.insert(slug.to_owned()) {
            continue;
        }
        let name = row
            .get("display_name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(slug);
        models.push(Model {
            id: slug.into(),
            name: name.into(),
            prompt_price: None,
            completion_price: None,
            efforts: efforts(row),
        });
        if let Some(window) = account_context(row) {
            windows.insert(slug.into(), window);
        }
    }
    Ok(Catalog { models, windows })
}

fn account_context(row: &Value) -> Option<ModelContext> {
    let tokens = |field| row.get(field).and_then(Value::as_usize).filter(|n| *n > 0);
    let default_window = tokens("context_window");
    let max_window = tokens("max_context_window")
        .filter(|&max| default_window.is_none_or(|default| max >= default));
    Some(ModelContext {
        default_window,
        max_window,
        limits: Limits::new(max_window.or(default_window)?, None),
    })
}

/// The public Models API supplies IDs and creation times but no context or
/// reasoning capability data. Exact documented models fill that gap;
/// unrecognized IDs remain unknown. Its order is unspecified, so newest come first.
pub(super) fn parse_api(response: &Value) -> Result<Catalog, String> {
    let rows = response
        .get("data")
        .and_then(Value::as_array)
        .ok_or("OpenAI returned an invalid API model list")?;
    let mut seen = BTreeSet::new();
    let mut dated = Vec::new();
    let mut windows = BTreeMap::new();
    for row in rows {
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        if validate_model(id).is_err() || other_api_endpoint(id) || !seen.insert(id.to_owned()) {
            continue;
        }
        let mut efforts = vec![Effort::Default];
        if let Some((documented, limits)) = documented_api_model(id) {
            efforts.extend_from_slice(documented);
            windows.insert(
                id.into(),
                ModelContext {
                    default_window: Some(limits.context),
                    max_window: Some(limits.context),
                    limits,
                },
            );
        }
        let created = row.get("created").and_then(Value::as_usize).unwrap_or(0);
        dated.push((
            created,
            Model {
                id: id.into(),
                name: id.into(),
                prompt_price: None,
                completion_price: None,
                efforts,
            },
        ));
    }
    dated.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    Ok(Catalog {
        models: dated.into_iter().map(|(_, model)| model).collect(),
        windows,
    })
}

/// Explicit reasoning levels and limits for exact model IDs documented on their
/// current pages at developers.openai.com/api/docs/models. The public Models API
/// has neither; there is no family or snapshot match. Subscription windows come
/// from account metadata and can differ from these.
fn documented_api_model(id: &str) -> Option<(&'static [Effort], Limits)> {
    const LIMITS: Limits = Limits {
        context: 1_050_000,
        input: Some(922_000),
        output: Some(128_000),
    };
    let efforts: &'static [Effort] = match id {
        "gpt-6-astra" | "gpt-6.1-sol" | "gpt-6.2-astra" | "gpt-6.2-sol" => &[
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ],
        "gpt-6-sol" | "gpt-6-luna" | "gpt-6.1-terra" => &[
            Effort::None,
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ],
        _ => return None,
    };
    Some((efforts, LIMITS))
}

/// The public catalog mixes endpoints. Omit established non-Responses families;
/// leave unrecognized IDs available rather than guessing their capabilities.
fn other_api_endpoint(id: &str) -> bool {
    [
        "text-embedding-",
        "text-moderation-",
        "omni-moderation-",
        "dall-e-",
        "gpt-image-",
        "chatgpt-image-",
        "whisper-",
        "tts-",
        "gpt-audio",
        "gpt-realtime",
        "gpt-live",
        "gpt-transcribe",
        "gpt-4o-audio-",
        "gpt-4o-mini-audio-",
        "gpt-4o-realtime-",
        "gpt-4o-mini-realtime-",
        "gpt-4o-transcribe",
        "gpt-4o-mini-transcribe",
        "gpt-4o-tts",
        "gpt-4o-mini-tts",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

fn efforts(row: &Value) -> Vec<Effort> {
    let mut result = vec![Effort::Default];
    if let Some(levels) = row
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
    {
        for level in levels {
            if let Some(name) = level.get("effort").and_then(Value::as_str)
                && let Ok(effort) = Effort::parse(name)
                && !result.contains(&effort)
            {
                result.push(effort);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_catalog() -> Catalog {
        let response = crate::json::parse(
            r#"{"data":[{"id":"gpt-6-astra"},{"id":"gpt-6.1-sol"},{"id":"gpt-6.2-sol"},{"id":"gpt-6.2-astra"},{"id":"gpt-6-sol"},{"id":"gpt-6-luna"},{"id":"gpt-6.1-terra"},{"id":"gpt-6.2-sol-2026-11-01"},{"id":"unknown-model"}]}"#,
        )
        .unwrap();
        parse_api(&response).unwrap()
    }

    #[test]
    fn api_catalog_uses_only_documented_exact_model_efforts() {
        let models = api_catalog().models;
        assert_eq!(models.len(), 9);
        for model in &models[..4] {
            assert_eq!(
                model.efforts,
                [
                    Effort::Default,
                    Effort::Low,
                    Effort::Medium,
                    Effort::High,
                    Effort::Xhigh,
                    Effort::Max
                ]
            );
        }
        for model in &models[4..7] {
            assert_eq!(
                model.efforts,
                [
                    Effort::Default,
                    Effort::None,
                    Effort::Low,
                    Effort::Medium,
                    Effort::High,
                    Effort::Xhigh,
                    Effort::Max
                ]
            );
        }
        assert_eq!(models[7].efforts, [Effort::Default]);
        assert_eq!(models[8].efforts, [Effort::Default]);
    }

    #[test]
    fn api_catalog_uses_documented_windows_for_exact_models_only() {
        let catalog = api_catalog();
        for id in [
            "gpt-6-astra",
            "gpt-6.1-sol",
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-6.1-terra",
        ] {
            let window = catalog.windows.get(id).unwrap();
            assert_eq!(window.default_window, Some(1_050_000));
            assert_eq!(window.max_window, Some(1_050_000));
            assert_eq!(window.limits.input_capacity(), 922_000);
            assert_eq!(window.limits.output, Some(128_000));
            assert_eq!(window.limits.output_allowance(922_000), 128_000);
        }
        assert!(!catalog.windows.contains_key("gpt-6.2-sol-2026-11-01"));
        assert!(!catalog.windows.contains_key("unknown-model"));
    }

    #[test]
    fn api_catalog_lists_newest_models_first_and_keeps_ties_in_order() {
        let response = crate::json::parse(
            r#"{"data":[{"id":"undated"},{"id":"older","created":100},{"id":"newest","created":300},{"id":"tie-a","created":200},{"id":"tie-b","created":200}]}"#,
        )
        .unwrap();
        let ids = parse_api(&response)
            .unwrap()
            .models
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, ["newest", "tie-a", "tie-b", "older", "undated"]);
    }

    #[test]
    fn api_catalog_omits_other_endpoint_families_and_keeps_unknown_models() {
        let response = crate::json::parse(
            r#"{"data":[
                {"id":"text-embedding-3-small"},
                {"id":"text-embedding-ada-002"},
                {"id":"omni-moderation-latest"},
                {"id":"text-moderation-stable"},
                {"id":"dall-e-3"},
                {"id":"gpt-image-2"},
                {"id":"chatgpt-image-latest"},
                {"id":"whisper-1"},
                {"id":"tts-1-hd"},
                {"id":"gpt-audio-1.5"},
                {"id":"gpt-realtime-2.1"},
                {"id":"gpt-live-1"},
                {"id":"gpt-transcribe"},
                {"id":"gpt-4o-audio-preview-2025-06-03"},
                {"id":"gpt-4o-mini-audio-preview"},
                {"id":"gpt-4o-realtime-preview"},
                {"id":"gpt-4o-mini-realtime-preview"},
                {"id":"gpt-4o-transcribe-diarize"},
                {"id":"gpt-4o-mini-transcribe"},
                {"id":"gpt-4o-mini-tts"},
                {"id":"gpt-6.1-sol","created":300},
                {"id":"ft:gpt-4.1:fixture:custom","created":200},
                {"id":"future-model","created":100}
            ]}"#,
        )
        .unwrap();
        let ids = parse_api(&response)
            .unwrap()
            .models
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            ["gpt-6.1-sol", "ft:gpt-4.1:fixture:custom", "future-model"]
        );
    }

    #[test]
    fn account_catalog_keeps_order_efforts_and_both_windows() {
        // Sanitized shape of the account catalog. No output cap is declared.
        let response = crate::json::parse(
            r#"{"models":[{"slug":"gpt-6.1-sol","display_name":"GPT-6.1-Sol","visibility":"list","context_window":500000,"max_context_window":872000,"supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"},{"effort":"high"},{"effort":"xhigh"},{"effort":"max"},{"effort":"ultra"}],"default_reasoning_level":"low"},{"slug":"hidden","visibility":"hidden","context_window":999999},{"slug":"second","visibility":"list","supported_reasoning_levels":[{"effort":"medium"}]},{"slug":"gpt-6.1-sol","visibility":"list","context_window":1}]}"#,
        )
        .unwrap();
        let catalog = parse(&response).unwrap();
        assert_eq!(
            catalog
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["gpt-6.1-sol", "second"]
        );
        assert_eq!(
            catalog.models[0].efforts,
            [
                Effort::Default,
                Effort::Low,
                Effort::Medium,
                Effort::High,
                Effort::Xhigh,
                Effort::Max,
                Effort::Ultra,
            ]
        );
        assert_eq!(catalog.models[1].efforts, [Effort::Default, Effort::Medium]);
        let window = catalog.windows.get("gpt-6.1-sol").unwrap();
        assert_eq!(window.default_window, Some(500_000));
        assert_eq!(window.max_window, Some(872_000));
        assert_eq!(window.limits.input_capacity(), 872_000);
        assert_eq!(window.limits.output, None);
        assert!(!catalog.windows.contains_key("second"));
    }

    #[test]
    fn account_catalog_uses_standard_when_maximum_is_absent_or_invalid() {
        for max in ["null", "0", "-1", "12.5", "\"872000\"", "271999"] {
            let row = crate::json::parse(&format!(
                r#"{{"context_window":272000,"max_context_window":{max}}}"#
            ))
            .unwrap();
            let window = account_context(&row).unwrap();
            assert_eq!(window.max_window, None, "{max}");
            assert_eq!(window.limits.context, 272_000, "{max}");
        }
        let standard_only = crate::json::parse(r#"{"context_window":272000}"#).unwrap();
        assert_eq!(
            account_context(&standard_only).unwrap().limits.context,
            272_000
        );
        let max_only = crate::json::parse(r#"{"max_context_window":872000}"#).unwrap();
        let window = account_context(&max_only).unwrap();
        assert_eq!(window.default_window, None);
        assert_eq!(window.limits.context, 872_000);
    }
}
