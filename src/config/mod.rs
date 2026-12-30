mod storage;

pub use storage::Store;

use crate::backend::CacheRetention;
pub use crate::backend::{validate_id as validate_backend_id, validate_model};
use crate::effort::Effort;
use crate::json::Value;
use crate::mode::Mode;
use std::collections::BTreeMap;
use std::path::Path;

/// Which inks the interface draws with. It never paints a background, so a choice that
/// does not match the terminal reads badly rather than drawing a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Follows the terminal's reported background, dark when it does not answer.
    #[default]
    Auto,
    Dark,
    Light,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Dark, Self::Light];

    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|theme| theme.id() == value)
            .ok_or_else(|| "Theme must be \"auto\", \"dark\" or \"light\"".into())
    }
}

// Deliberately no Debug implementation: settings contain a plaintext credential.
#[derive(Clone)]
pub struct Settings {
    /// The saved backend for new conversations. A resumed conversation keeps its own selection.
    pub backend_id: String,
    pub credentials: BTreeMap<String, String>,
    pub api_key: String,
    pub model: String,
    pub effort: Effort,
    /// `context.auto_compact_percent`: applies to every conversation, not only new ones.
    pub auto_compact: u8,
    /// `context.prompt_cache`: how long Claude prompt caches last, for every conversation.
    pub cache_retention: CacheRetention,
    /// `appearance.theme`: which inks the interface draws with, for every conversation.
    pub theme: Theme,
    /// `mode`: the default for new conversations.
    pub default_mode: Mode,
}

pub struct ServiceError {
    pub diagnostic: String,
    pub settings: Option<&'static str>,
}

impl From<String> for ServiceError {
    fn from(diagnostic: String) -> Self {
        Self {
            diagnostic,
            settings: None,
        }
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.diagnostic)?;
        if let Some(settings) = self.settings {
            write!(formatter, "; open {settings}")?;
        }
        Ok(())
    }
}

impl Settings {
    pub fn unconfigured() -> Self {
        Self {
            backend_id: "openrouter".into(),
            credentials: BTreeMap::new(),
            api_key: String::new(),
            model: String::new(),
            effort: Effort::Default,
            auto_compact: crate::context::AUTO_COMPACT_DEFAULT,
            cache_retention: CacheRetention::default(),
            theme: Theme::default(),
            default_mode: Mode::default(),
        }
    }

    pub fn has_model(&self) -> bool {
        !self.model.is_empty()
    }

    pub fn services(&self, home: &Path, id: &str) -> Result<crate::backend::Services, String> {
        self.service_status(home, id)
            .map_err(|error| error.to_string())
    }

    pub fn service_status(
        &self,
        home: &Path,
        id: &str,
    ) -> Result<crate::backend::Services, ServiceError> {
        if crate::auth::account_backend(id) {
            let session = crate::auth::AccountStore::new(home.to_path_buf(), id)
                .active()?
                .ok_or_else(|| ServiceError {
                    diagnostic: match id {
                        "openai" => "OpenAI has no active ChatGPT account",
                        "anthropic" => "Anthropic has no active Claude account",
                        _ => unreachable!(),
                    }
                    .into(),
                    settings: Some("Settings > Providers"),
                })?;
            crate::backend::Services::for_credential(&session.credential()).map_err(Into::into)
        } else {
            let key = self
                .credential_for(id)
                .filter(|key| !key.is_empty())
                .ok_or_else(|| {
                    let name = crate::backend::available()
                        .iter()
                        .find(|info| info.id == id)
                        .map_or(id, |info| info.name);
                    ServiceError {
                        diagnostic: format!("{name} has no saved API key"),
                        settings: Some("Settings > Providers"),
                    }
                })?;
            crate::backend::Services::for_backend(id, key.to_owned()).map_err(Into::into)
        }
    }

    pub fn configured_services(&self, home: &Path) -> Vec<crate::backend::Services> {
        crate::backend::available()
            .iter()
            .filter_map(|provider| self.services(home, provider.id).ok())
            .collect()
    }

    pub fn new(api_key: String, model: String) -> Result<Self, String> {
        Self::selected("openrouter", api_key, model)
    }

    pub fn selected(backend_id: &str, api_key: String, model: String) -> Result<Self, String> {
        let api_key = api_key.trim().to_string();
        let model = model.trim().to_string();
        validate_backend_id(backend_id)?;
        validate_saved_key(backend_id, &api_key)?;
        validate_model(&model)?;
        Ok(Self {
            backend_id: backend_id.into(),
            credentials: if api_key.is_empty() {
                BTreeMap::new()
            } else {
                BTreeMap::from([(backend_id.into(), api_key.clone())])
            },
            api_key,
            model,
            effort: Effort::Default,
            auto_compact: crate::context::AUTO_COMPACT_DEFAULT,
            cache_retention: CacheRetention::default(),
            theme: Theme::default(),
            default_mode: Mode::default(),
        })
    }

    pub(crate) fn register_secrets(&self, redactor: &crate::redact::Redactor) {
        for key in self
            .credentials
            .values()
            .chain(std::iter::once(&self.api_key))
        {
            redactor.add_secret(key.clone());
        }
    }

    pub fn credential_for(&self, backend_id: &str) -> Option<&str> {
        if backend_id == self.backend_id && !self.api_key.is_empty() {
            Some(&self.api_key)
        } else {
            self.credentials.get(backend_id).map(String::as_str)
        }
    }

    pub fn select_backend(&mut self, backend_id: &str, key: String) -> Result<(), String> {
        validate_backend_id(backend_id)?;
        validate_saved_key(backend_id, &key)?;
        self.backend_id = backend_id.into();
        self.api_key = key.clone();
        if !key.is_empty() {
            self.credentials.insert(backend_id.into(), key);
        }
        Ok(())
    }

    pub(super) fn parse(document: &Value) -> Result<Self, String> {
        let selection = document
            .get("selection")
            .ok_or("Missing selection.backend and selection.model")?;
        if !matches!(selection, Value::Object(_)) {
            return Err("selection must be an object".into());
        }
        if document.get("openrouter").is_some() {
            return Err("Unsupported root openrouter settings".into());
        }
        if document
            .get("backends")
            .is_some_and(|value| !matches!(value, Value::Object(_)))
        {
            return Err("backends must be an object".into());
        }
        let backend_id = selection
            .get("backend")
            .ok_or("Missing selection.backend")?
            .as_str()
            .ok_or("selection.backend must be a string")?;
        validate_backend_id(backend_id)?;
        let provider = document
            .get("backends")
            .and_then(|value| value.get(backend_id));
        if provider.is_some_and(|value| !matches!(value, Value::Object(_))) {
            return Err(format!("backends.{backend_id} must be an object"));
        }
        if provider
            .and_then(|value| value.get("api_key"))
            .is_some_and(|value| value.as_str().is_none())
        {
            return Err(format!("backends.{backend_id}.api_key must be a string"));
        }
        let credentials: BTreeMap<String, String> = document
            .get("backends")
            .and_then(|value| match value {
                Value::Object(entries) => Some(entries),
                _ => None,
            })
            .into_iter()
            .flat_map(|entries| entries.iter())
            .filter_map(|(id, settings)| {
                settings
                    .get("api_key")
                    .and_then(Value::as_str)
                    .map(|key| (id.clone(), key.into()))
            })
            .collect();
        let api_key = provider
            .and_then(|value| value.get("api_key"))
            .and_then(Value::as_str)
            .unwrap_or("");
        validate_saved_key(backend_id, api_key)?;
        let model = selection
            .get("model")
            .ok_or("Missing selection.model")?
            .as_str()
            .ok_or("selection.model must be a string")?;
        validate_model(model)?;
        let mut settings = Self {
            backend_id: backend_id.into(),
            credentials,
            api_key: api_key.into(),
            model: model.into(),
            effort: Effort::Default,
            auto_compact: crate::context::AUTO_COMPACT_DEFAULT,
            cache_retention: CacheRetention::default(),
            theme: Theme::default(),
            default_mode: Mode::default(),
        };
        if let Some(value) = selection.get("effort") {
            settings.effort = Effort::parse(value.as_str().ok_or("Invalid selected effort")?)?;
        }
        // Configurations written before this preference load with the default.
        if let Some(context) = document.get("context") {
            if !matches!(context, Value::Object(_)) {
                return Err("context must be an object".into());
            }
            if let Some(value) = context.get("auto_compact_percent") {
                settings.auto_compact = value
                    .as_usize()
                    .ok_or_else(|| "Auto-compact must be a whole percentage from 1 to 99".into())
                    .and_then(crate::context::auto_compact_percent)
                    .map_err(|error| format!("Invalid context.auto_compact_percent: {error}"))?;
            }
            if let Some(value) = context.get("prompt_cache") {
                settings.cache_retention = value
                    .as_str()
                    .ok_or_else(|| "Prompt cache must be \"5m\" or \"1h\"".into())
                    .and_then(CacheRetention::parse)
                    .map_err(|error| format!("Invalid context.prompt_cache: {error}"))?;
            }
        }
        if let Some(appearance) = document.get("appearance") {
            if !matches!(appearance, Value::Object(_)) {
                return Err("appearance must be an object".into());
            }
            if let Some(value) = appearance.get("theme") {
                settings.theme = value
                    .as_str()
                    .ok_or_else(|| "Theme must be \"auto\", \"dark\" or \"light\"".into())
                    .and_then(Theme::parse)
                    .map_err(|error| format!("Invalid appearance.theme: {error}"))?;
            }
        }
        if let Some(value) = document.get("mode") {
            settings.default_mode = value
                .as_str()
                .and_then(Mode::parse)
                .ok_or("Invalid mode: use inspect or full")?;
        }
        Ok(settings)
    }
}

fn validate_saved_key(backend_id: &str, key: &str) -> Result<(), String> {
    if !key.is_empty() && crate::backend::info(backend_id).is_some_and(|info| info.uses_api_key()) {
        crate::backend::validate_credential(backend_id, key)?;
    }
    Ok(())
}

pub fn environment_settings(
    key: Option<String>,
    model: Option<String>,
) -> Result<Option<Settings>, String> {
    match (key, model) {
        (Some(key), Some(model)) => Settings::new(key, model).map(Some),
        (None, None) => Ok(None),
        _ => Err("Both OPENROUTER_API_KEY and OPENROUTER_MODEL are needed for environment-only configuration; run jecode setup instead".into()),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod api_key_tests;
