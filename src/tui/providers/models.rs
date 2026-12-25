use super::super::{
    App, Kind,
    selector::{self, Choice, Purpose, Selector, Setting},
};

impl App {
    pub(in crate::tui) fn settings_menu(&self) -> Selector {
        let settings = &self.config.settings;
        Selector::settings(
            &settings.model,
            settings.effort,
            settings.auto_compact,
            settings.cache_retention,
            settings.default_mode,
            settings.theme,
        )
    }

    pub(in crate::tui) fn context_menu(&self) -> Selector {
        let settings = &self.config.settings;
        Selector::context_settings(settings.auto_compact, settings.cache_retention)
    }

    pub(in crate::tui) fn models_menu(&self, defaults: bool) -> Selector {
        let facts = self.facts();
        let services = self.catalog_services.as_ref().unwrap_or(&facts.services);
        let current = if defaults && services.id() == self.config.settings.backend_id {
            &self.config.settings.model
        } else if !defaults && services.id() == facts.backend_id {
            &facts.model
        } else {
            ""
        };
        let mut menu = Selector::models(&self.catalog, defaults, current);
        let id = services.id();
        let name = crate::backend::info(id).map_or(id, |entry| entry.name);
        menu.context = format!("{name} · {}", selector::access(id));
        if let Some(detail) = self.provider_account_detail(services) {
            menu.context.push_str(&format!(" · {detail}"));
        }
        menu
    }

    pub(in crate::tui) fn open_settings(&mut self) {
        self.settings_filters.clear();
        self.state.selector = Some(self.settings_menu());
    }

    pub(in crate::tui) fn open_model_providers(&mut self, defaults: bool) {
        let services = self.config.settings.configured_services(&self.home());
        let target = if defaults {
            self.config.settings.backend_id.as_str()
        } else {
            self.facts().backend_id
        };
        let Some(service) = services
            .iter()
            .find(|service| service.id() == target)
            .or_else(|| services.first())
        else {
            self.finish_setting(
                Kind::Error,
                "No configured provider. Open Settings › Providers.",
                vec![],
            );
            return;
        };
        self.load_provider_models(service.id(), defaults);
    }

    pub(in crate::tui) fn load_provider_models(&mut self, id: &'static str, defaults: bool) {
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
            Ok(services) => self.load_catalog_for(
                crate::tui::jobs::CatalogPurpose::Models { defaults, id: None },
                services,
            ),
            Err(error) => self.finish_setting(Kind::Error, &error, vec![]),
        }
    }

    pub(in crate::tui) fn model_tab(&mut self) -> Result<(), String> {
        let Some(menu) = self.state.selector.as_ref() else {
            return Ok(());
        };
        if matches!(menu.purpose, Purpose::Settings)
            && matches!(menu.chosen(), Some(Choice::Setting(Setting::Model)))
        {
            return self.choose(Choice::Setting(Setting::Effort));
        }
        let Purpose::Models { defaults } = menu.purpose else {
            return Ok(());
        };
        let services = self.config.settings.configured_services(&self.home());
        let mut menu = self.provider_menu(defaults, &services);
        menu.previous = self.state.selector.take().map(Box::new);
        self.state.selector = Some(menu);
        Ok(())
    }

    pub(in crate::tui) fn model_catalog_failed(&mut self, defaults: bool, error: &str) {
        let services = self.config.settings.configured_services(&self.home());
        if services.len() < 2 {
            self.finish_setting(Kind::Error, error, vec![]);
            return;
        }
        // A failed catalog has no model list from which to Tab to another route.
        let mut menu = self.provider_menu(defaults, &services);
        menu.parent = defaults.then_some("Settings");
        self.catalog_services = None;
        self.state.selector = Some(menu);
        self.warn(error);
    }

    fn provider_menu(&self, defaults: bool, services: &[crate::backend::Services]) -> Selector {
        let mut menu = Selector::providers(
            services,
            defaults,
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
}
