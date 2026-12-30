//! Model and configured-provider switching for the active conversation.

use super::{
    App, Kind,
    jobs::{CatalogPurpose, Job},
    selector::{self, Purpose, Selector},
};
use crate::{
    auth::AccountStore,
    backend::{self, Services},
};
use std::path::PathBuf;

impl App {
    pub(super) fn home(&self) -> PathBuf {
        self.config
            .store
            .path()
            .parent()
            .expect("configuration directory")
            .to_path_buf()
    }

    pub(super) fn provider_account_detail(&self, services: &Services) -> Option<String> {
        if !matches!(services.id(), "openai" | "anthropic") {
            return None;
        }
        let identity = services.account()?;
        let provider = services.id();
        let plan = if provider == "anthropic" {
            "Claude"
        } else {
            "ChatGPT"
        };
        match AccountStore::new(self.home(), provider).accounts() {
            Ok(accounts) => Some(
                accounts
                    .into_iter()
                    .find(|account| account.identity == identity)
                    .map_or_else(
                        || format!("{plan} account unavailable"),
                        |account| {
                            let detail = if account.detail.is_empty() {
                                &account.label
                            } else {
                                &account.detail
                            };
                            if account.enabled {
                                format!("Using {plan} plan · {detail}")
                            } else {
                                format!("{plan} account signed out · {detail}")
                            }
                        },
                    ),
            ),
            Err(error) => Some(format!("{plan} account unavailable · {error}")),
        }
    }

    pub(in crate::tui) fn models_menu(&self) -> Selector {
        let facts = self.facts();
        let services = self.catalog_services.as_ref().unwrap_or(&facts.services);
        let current = if services.id() == facts.backend_id {
            facts.model.as_str()
        } else {
            ""
        };
        let mut menu = Selector::models(&self.catalog, current);
        let id = services.id();
        let name = backend::info(id).map_or(id, |entry| entry.name);
        menu.context = format!("{name} · {}", selector::access(id));
        if let Some(detail) = self.provider_account_detail(services) {
            menu.context.push_str(&format!(" · {detail}"));
        }
        menu
    }

    pub(in crate::tui) fn open_model_providers(&mut self) {
        let services = self.config.settings.configured_services(&self.home());
        let target = self.facts().backend_id;
        let Some(service) = services
            .iter()
            .find(|service| service.id() == target)
            .or_else(|| services.first())
        else {
            self.finish_setting(
                Kind::Error,
                "No configured provider. Run `jecode setup` in a terminal.",
            );
            return;
        };
        self.load_provider_models(service.id());
    }

    pub(in crate::tui) fn load_provider_models(&mut self, id: &'static str) {
        let facts = self.facts();
        let configured = self.config.settings.services(&self.home(), id);
        let services = if !facts.needs_configuration
            && facts.backend_id == id
            && configured
                .as_ref()
                .ok()
                .and_then(|service| service.account())
                == facts.services.account()
        {
            Ok(facts.services.clone())
        } else {
            configured
        };
        drop(facts);
        match services {
            Ok(services) => self.load_catalog_for(CatalogPurpose::Models { id: None }, services),
            Err(error) => self.finish_setting(Kind::Error, &error),
        }
    }

    pub(in crate::tui) fn model_tab(&mut self) -> Result<(), String> {
        let Some(menu) = self.state.selector.as_ref() else {
            return Ok(());
        };
        if !matches!(menu.purpose, Purpose::Models) {
            return Ok(());
        }
        let services = self.config.settings.configured_services(&self.home());
        let mut menu = self.provider_menu(&services);
        menu.previous = self.state.selector.take().map(Box::new);
        self.state.selector = Some(menu);
        Ok(())
    }

    pub(in crate::tui) fn model_catalog_failed(&mut self, error: &str) {
        let services = self.config.settings.configured_services(&self.home());
        if services.len() < 2 {
            self.finish_setting(Kind::Error, error);
            return;
        }
        let menu = self.provider_menu(&services);
        self.catalog_services = None;
        self.state.selector = Some(menu);
        self.warn(error);
    }

    fn provider_menu(&self, services: &[Services]) -> Selector {
        let mut menu = Selector::providers(
            services,
            self.facts().backend_id,
            &self.config.settings.backend_id,
        );
        for (option, service) in menu.options.iter_mut().zip(services) {
            if let Some(detail) = self.provider_account_detail(service) {
                option.fact.push_str(&format!(" · {detail}"));
            }
        }
        if let Some(selected) = self.catalog_services.as_ref().and_then(|selected| {
            services
                .iter()
                .position(|service| service.id() == selected.id())
        }) {
            menu.selected = selected;
        }
        menu
    }

    pub(in crate::tui) fn load_catalog(&mut self, purpose: CatalogPurpose) {
        let services = self.facts().services.clone();
        self.load_catalog_for(purpose, services);
    }

    pub(in crate::tui) fn load_catalog_for(&mut self, purpose: CatalogPurpose, services: Services) {
        let (title, context) = match &purpose {
            CatalogPurpose::Models { .. } => ("Model", "this conversation"),
            CatalogPurpose::Effort { model, .. } => ("Effort", model.as_str()),
        };
        let mut menu = Selector::loading(title, "Loading model catalog…");
        context.clone_into(&mut menu.context);
        self.state.selector = Some(menu);
        self.state.clear_notice();
        self.catalog_services = Some(services.clone());
        self.job = Some(Job::catalog(services, purpose));
    }
}
