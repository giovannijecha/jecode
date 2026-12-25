use super::{Badge, Choice, OptionRow, Purpose, SETTINGS, Selector, row};

pub fn access(id: &str) -> &'static str {
    match id {
        "openai" => "ChatGPT plan",
        "anthropic" => "Claude plan",
        _ => "API key",
    }
}

impl Selector {
    /// Settings shows all access methods, including ones not yet configured.
    pub fn access_methods(configured: &[(&'static str, bool)], counts: [Option<usize>; 2]) -> Self {
        let mut options = configured
            .iter()
            .filter_map(|(id, saved)| {
                crate::backend::info(id)
                    .filter(|provider| provider.uses_api_key())
                    .map(|provider| OptionRow {
                        badge: saved.then_some(Badge::Note("configured".into())),
                        ..row(provider.name, "API key", Choice::ApiKey(provider.id))
                    })
            })
            .collect::<Vec<_>>();
        for (provider, count) in ["openai", "anthropic"].into_iter().zip(counts) {
            let accounts = count.map_or_else(
                || "unavailable".into(),
                |count| crate::tui::text::counted(count, "account"),
            );
            options.push(row(
                provider_name(provider),
                format!("{} · {accounts}", access(provider)),
                Choice::Provider(provider),
            ));
        }
        let mut menu = Self::new("Providers", Purpose::Access, options);
        menu.parent = Some(SETTINGS);
        menu
    }
    pub fn accounts(
        provider: &'static str,
        accounts: &[crate::auth::Account],
        active: Option<&str>,
    ) -> Self {
        let mut options: Vec<_> = accounts
            .iter()
            .enumerate()
            .map(|(index, account)| OptionRow {
                badge: if active == Some(account.id.as_str()) {
                    Some(Badge::Current)
                } else if !account.enabled {
                    Some(Badge::Note("unavailable".into()))
                } else {
                    None
                },
                search: account.detail.clone(),
                ..row(
                    account.label.clone(),
                    account.detail.clone(),
                    Choice::Account(index),
                )
            })
            .collect();
        options.push(row("Add account", "", Choice::AddAccount));
        let mut menu = Self::new(provider_name(provider), Purpose::Accounts, options);
        menu.parent = Some("Providers");
        menu.context = if provider == "anthropic" {
            "Claude accounts"
        } else {
            "ChatGPT accounts"
        }
        .into();
        menu
    }

    pub fn configured_key(&self) -> Option<&'static str> {
        let Choice::ApiKey(id) = self.chosen()? else {
            return None;
        };
        let row = &self.options[self.filtered[self.selected].index];
        row.badge.as_ref().map(|_| id)
    }

    pub fn providers(
        services: &[crate::backend::Services],
        defaults: bool,
        current: &str,
        saved: &str,
    ) -> Self {
        let options = services
            .iter()
            .map(|service| {
                let id = service.id();
                let registered = crate::backend::info(id);
                let name = registered.map_or(id, |entry| entry.name);
                let fact = access(id);
                OptionRow {
                    badge: if defaults && id == saved {
                        Some(Badge::Default)
                    } else if id == current {
                        Some(Badge::Current)
                    } else if id == saved {
                        Some(Badge::Default)
                    } else {
                        None
                    },
                    ..row(name, fact, Choice::Provider(id))
                }
            })
            .collect();
        let mut menu = Self::new("Provider", Purpose::Providers { defaults }, options);
        menu.parent = Some(if defaults { "Default model" } else { "Model" });
        menu.selected = services
            .iter()
            .position(|service| service.id() == if defaults { saved } else { current })
            .unwrap_or(0);
        menu
    }
}

fn provider_name(provider: &str) -> &'static str {
    if provider == "anthropic" {
        "Anthropic"
    } else {
        "OpenAI"
    }
}
