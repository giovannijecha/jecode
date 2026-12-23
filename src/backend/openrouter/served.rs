//! Provider, usage and costs reported by OpenRouter for served requests.

use crate::backend::Charges;
use crate::json::Value;

pub(super) fn usage(value: Option<&Value>) -> Option<crate::backend::Usage> {
    let value = value?;
    let input_tokens = value.get("prompt_tokens").and_then(Value::as_usize);
    let output_tokens = value.get("completion_tokens").and_then(Value::as_usize);
    let total_tokens = value.get("total_tokens").and_then(Value::as_usize);
    let cached_tokens = value
        .get("prompt_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .and_then(Value::as_usize);
    let cache_write_tokens = value
        .get("prompt_tokens_details")
        .and_then(|details| details.get("cache_write_tokens"))
        .and_then(Value::as_usize);
    let reasoning_tokens = value
        .get("completion_tokens_details")
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(Value::as_usize);
    (input_tokens.is_some()
        || output_tokens.is_some()
        || total_tokens.is_some()
        || cached_tokens.is_some()
        || cache_write_tokens.is_some()
        || reasoning_tokens.is_some())
    .then_some(crate::backend::Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_tokens,
        cache_write_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        reasoning_tokens,
    })
}

/// One response, possibly split across cumulative SSE snapshots. Only the
/// final report is added to the turn; never sum updates for the same request.
#[derive(Default)]
pub(super) struct Report {
    pub tokens: Option<crate::backend::Usage>,
    selected: Option<String>,
    fallback: Option<String>,
    cost: Option<f64>,
    byok: bool,
    upstream: Option<f64>,
    has_usage: bool,
}

impl Report {
    pub fn from_response(value: &Value) -> Self {
        let mut report = Self::default();
        report.update(value);
        report
    }

    pub fn update(&mut self, value: &Value) -> Option<crate::backend::Usage> {
        if let Some(selected) = selected_provider(value) {
            self.selected = Some(selected.into());
        } else if self.selected.is_none()
            && let Some(provider) = provider(value)
        {
            self.fallback = Some(provider.into());
        }
        let data @ Value::Object(_) = value.get("usage")? else {
            return None;
        };
        self.has_usage = true;
        self.cost = number(data.get("cost")).or(self.cost);
        if let Some(Value::Bool(byok)) = data.get("is_byok") {
            self.byok = *byok;
        }
        self.upstream = number(
            data.get("cost_details")
                .and_then(|details| details.get("upstream_inference_cost")),
        )
        .or(self.upstream);
        let update = usage(Some(data))?;
        self.tokens.get_or_insert_default().update(update);
        self.tokens
    }

    /// An error without serving metadata may have happened before dispatch.
    pub fn failure_charges(&self) -> Option<Box<Charges>> {
        (self.has_usage || self.selected.is_some() || self.fallback.is_some())
            .then(|| Box::new(self.charges()))
    }

    /// Every completed request counts, even when its price is unknown.
    pub fn charges(&self) -> Charges {
        let provider = self.selected.as_ref().or(self.fallback.as_ref());
        let tokens = self.tokens.unwrap_or_default();
        Charges {
            providers: provider.into_iter().cloned().collect(),
            requests: 1,
            priced: usize::from(self.cost.is_some()),
            cost: self.cost.unwrap_or_default(),
            cached: tokens.cached_tokens.unwrap_or_default(),
            cache_written: tokens.cache_write_tokens.unwrap_or_default(),
            byok: self.byok,
            upstream: if self.byok {
                self.upstream.unwrap_or_default()
            } else {
                0.0
            },
        }
    }
}

fn provider(value: &Value) -> Option<&str> {
    value
        .get("provider")?
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn selected_provider(value: &Value) -> Option<&str> {
    value
        .get("openrouter_metadata")?
        .get("endpoints")?
        .get("available")?
        .as_array()?
        .iter()
        .filter(|entry| entry.get("selected") == Some(&Value::Bool(true)))
        .find_map(provider)
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(total: &mut Charges, provider: Option<&str>, usage: Option<&Value>) {
        let response = Value::object([
            ("provider", Value::optional(provider.map(str::to_owned))),
            ("usage", usage.cloned().unwrap_or(Value::Null)),
        ]);
        total.include(&Report::from_response(&response).charges());
    }

    fn usage(text: &str) -> Value {
        crate::json::parse(text).unwrap()
    }

    #[test]
    fn provider_total_precedes_component_counts_and_zero_is_reported() {
        let reported = super::usage(Some(&usage(
            r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":17}"#,
        )))
        .unwrap();
        assert_eq!(reported.context_tokens(), Some(17));
        assert_eq!(
            super::usage(Some(&usage(r#"{"total_tokens":0}"#)))
                .unwrap()
                .context_tokens(),
            Some(0)
        );
        assert_eq!(
            super::usage(Some(&usage(r#"{"completion_tokens":5}"#)))
                .unwrap()
                .context_tokens(),
            None
        );
        assert_eq!(
            super::usage(Some(&usage(r#"{"prompt_tokens":0}"#)))
                .unwrap()
                .context_tokens(),
            Some(0)
        );
    }

    #[test]
    fn usage_updates_preserve_known_components_without_reusing_stale_totals() {
        let mut prior = super::usage(Some(&usage(
            r#"{"prompt_tokens":100,"completion_tokens":10,"total_tokens":110}"#,
        )))
        .unwrap();
        prior.update(super::usage(Some(&usage(r#"{"completion_tokens":20}"#))).unwrap());
        assert_eq!(prior.context_tokens(), Some(120));
        assert_eq!(prior.total_tokens, None);
        let unrelated = super::usage(Some(&usage(r#"{"completion_tokens":20}"#))).unwrap();
        assert_eq!(unrelated.context_tokens(), None);
    }

    #[test]
    fn reported_providers_and_charges_are_summed_without_estimates() {
        let mut charges = Charges::default();
        assert_eq!(charges.describe(), None);
        record(
            &mut charges,
            Some("Baidu"),
            Some(&usage(
                r#"{"cost":0.0021,"prompt_tokens_details":{"cached_tokens":12000}}"#,
            )),
        );
        record(
            &mut charges,
            Some(" baidu "),
            Some(&usage(r#"{"cost":0.001}"#)),
        );
        assert_eq!(
            charges.describe().unwrap(),
            "Served by Baidu · $0.0031 charged · 12k cached"
        );
        // Missing or invalid costs stay unknown and are not counted as free.
        record(
            &mut charges,
            Some("DeepInfra"),
            Some(&usage(r#"{"cost":"0.5"}"#)),
        );
        record(&mut charges, None, None);
        record(&mut charges, Some("Novita"), Some(&usage(r#"{"cost":-1}"#)));
        record(&mut charges, Some("Groq"), Some(&usage("{}")));
        assert_eq!(
            charges.describe().unwrap(),
            "Served by Baidu, DeepInfra +2 · $0.0031 charged for 2 of 6 requests · 12k cached"
        );
    }

    #[test]
    fn own_key_requests_report_the_upstream_charge_separately() {
        let mut charges = Charges::default();
        record(
            &mut charges,
            Some("OpenAI"),
            Some(&usage(
                r#"{"cost":0,"is_byok":true,"cost_details":{"upstream_inference_cost":0.012}}"#,
            )),
        );
        assert_eq!(
            charges.describe().unwrap(),
            "Served by OpenAI · $0 charged · BYOK $0.012 upstream"
        );
        let mut unknown = Charges::default();
        record(&mut unknown, None, Some(&usage(r#"{"is_byok":true}"#)));
        assert_eq!(unknown.describe().unwrap(), "BYOK");
    }

    #[test]
    fn cache_writes_are_parsed_and_summed_separately_from_reads() {
        let written =
            usage(r#"{"prompt_tokens_details":{"cached_tokens":0,"cache_write_tokens":2048}}"#);
        let read =
            usage(r#"{"prompt_tokens_details":{"cached_tokens":1024,"cache_write_tokens":0}}"#);
        assert_eq!(
            super::usage(Some(&written)).unwrap().cache_write_tokens,
            Some(2048)
        );
        assert_eq!(super::usage(Some(&read)).unwrap().cached_tokens, Some(1024));
        let mut total = Charges::default();
        record(&mut total, None, Some(&written));
        record(&mut total, None, Some(&read));
        assert_eq!((total.cached, total.cache_written), (1024, 2048));
        assert_eq!(
            total.describe().unwrap(),
            "1k cached · 2k cache write tokens"
        );
    }
}
