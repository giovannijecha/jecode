//! Selector choices, model/effort application and theme synchronization.

use super::{
    App, Kind,
    held::{self, Deferred},
    jobs::{CatalogPurpose, Job, ResultValue},
    selector::{Choice, Purpose, Selector},
    theme,
};
use crate::{backend, config::Theme, effort::Effort};

impl App {
    pub(super) fn choose(&mut self, choice: Choice) -> Result<(), String> {
        let menu = self.state.selector.take().unwrap();
        match (choice, &menu.purpose) {
            (Choice::Copy(index), Purpose::Copy) => self.choose_copy(index),
            (
                Choice::Session(index),
                Purpose::Sessions {
                    current, launch, ..
                },
            ) => {
                let id = self.saved_sessions[index].id.clone();
                if menu.delete_target() == Some(index) {
                    self.state.selector = Some(menu);
                    self.start_delete(&id)?;
                } else if Some(index) != *current {
                    if let Some(selection) = launch {
                        self.resume_with_selection(&id, selection)?;
                    } else {
                        self.resume_session(&id);
                    }
                }
            }
            (Choice::Model(index), Purpose::Models) => {
                let model = self.catalog[index].clone();
                let current = self.facts().effort;
                self.show_efforts(model, current);
                let efforts = self.state.selector.as_mut().unwrap();
                efforts.parent = Some("Model");
                efforts.previous = Some(Box::new(menu));
            }
            (Choice::Provider(id), Purpose::Providers) => self.load_provider_models(id),
            (Choice::Effort(effort), Purpose::Efforts { model }) => {
                self.apply_selection(model.id.clone(), effort)
            }
            (Choice::Mode(mode), Purpose::Mode { .. }) => self.apply_mode(mode),
            _ => {
                self.state.selector = Some(menu);
            }
        }
        Ok(())
    }

    pub(super) fn finish_setting(&mut self, kind: Kind, result: &str) {
        self.catalog_services = None;
        self.local_finish(kind, result);
    }

    pub(super) fn finish_setting_change(&mut self, kind: Kind, result: &str) {
        self.catalog_services = None;
        self.local_finish_change(kind, result);
    }

    pub(super) fn cancel_setting(&mut self) {
        self.catalog_services = None;
        self.local_finish_quiet(
            Kind::Warning,
            "Selection cancelled · previous settings kept",
        );
    }

    pub(super) fn apply_selection(&mut self, model: String, effort: Effort) {
        self.state.selector = None;
        let selected = self.catalog_services.take();
        if self.agent.is_none() {
            let facts = self.facts();
            let provider = selected
                .as_ref()
                .map(backend::Services::id)
                .filter(|id| *id != facts.backend_id);
            let notice = format!(
                "Model: {} → {} · from the next turn",
                held::selection(
                    provider.map(|_| facts.backend_id),
                    &facts.model,
                    facts.effort
                ),
                held::selection(provider, &model, effort)
            );
            drop(facts);
            self.defer(Deferred::Model {
                model,
                effort,
                services: selected,
            });
            self.finish_setting_change(Kind::Notice, &notice);
        } else {
            match self.switch_model(model, effort, selected) {
                Ok(notice) => self.finish_setting_change(Kind::Notice, &notice),
                Err(error) => self.finish_setting(Kind::Error, &error),
            }
        }
    }

    /// Switches this conversation's model, reconnecting when `selected` is
    /// another provider or account; returns the change as its notice reads.
    pub(super) fn switch_model(
        &mut self,
        model: String,
        effort: Effort,
        selected: Option<backend::Services>,
    ) -> Result<String, String> {
        let agent = self.agent.as_mut().unwrap();
        let previous_provider = agent.backend_id();
        let previous_model = agent.model().to_owned();
        let previous_effort = agent.effort();
        agent.select_model(model.clone(), effort, selected)?;
        let changed = agent.backend_id() != previous_provider;
        let notice = format!(
            "Model: {} → {} · this conversation",
            held::selection(
                changed.then_some(previous_provider),
                &previous_model,
                previous_effort
            ),
            held::selection(changed.then_some(agent.backend_id()), &model, effort)
        );
        self.archive = agent.archive();
        self.state.effort = effort.name().into();
        self.refresh_context();
        Ok(notice)
    }

    pub(super) fn poll_job(&mut self) -> Result<bool, String> {
        if !self.job.as_ref().is_some_and(Job::finished) {
            return Ok(false);
        }
        let ResultValue::Catalog(purpose, result) = self.job.take().unwrap().finish()?;
        self.state.selector = None;
        match result {
            Err(error) => match purpose {
                CatalogPurpose::Models { id: Some(id) } => {
                    self.apply_selection(id, Effort::Default);
                }
                CatalogPurpose::Models { id: None } => self.model_catalog_failed(&error),
                CatalogPurpose::Effort { .. } => self.finish_setting(Kind::Error, &error),
            },
            Ok(models) => {
                self.catalog = models;
                match purpose {
                    CatalogPurpose::Models { id: None } => {
                        if self.catalog.is_empty() {
                            self.model_catalog_failed("No models available");
                        } else {
                            self.state.selector = Some(self.models_menu());
                        }
                    }
                    CatalogPurpose::Models { id: Some(id) } => {
                        if let Some(model) =
                            self.catalog.iter().find(|model| model.id == id).cloned()
                        {
                            self.show_efforts(model, self.facts().effort);
                        } else {
                            self.apply_selection(id, Effort::Default);
                        }
                    }
                    CatalogPurpose::Effort { model, effort } => {
                        if let Some(model) =
                            self.catalog.iter().find(|value| value.id == model).cloned()
                        {
                            if let Some(effort) = effort {
                                if model.efforts.contains(&effort)
                                    || self
                                        .catalog_services
                                        .as_ref()
                                        .is_some_and(|services| !services.validates_effort())
                                {
                                    self.apply_selection(model.id, effort);
                                } else {
                                    self.finish_setting(
                                        Kind::Error,
                                        &format!(
                                            "{} does not support effort {}",
                                            model.id,
                                            effort.name()
                                        ),
                                    );
                                }
                            } else {
                                self.show_efforts(model, self.facts().effort);
                            }
                        } else {
                            self.finish_setting(
                                Kind::Error,
                                "Current model is not available in this catalog",
                            );
                        }
                    }
                }
            }
        }
        Ok(true)
    }

    fn show_efforts(&mut self, model: backend::Model, current: Effort) {
        let unknown = model.efforts == [Effort::Default];
        let mut menu = Selector::efforts(model, current);
        if unknown
            && self
                .catalog_services
                .as_ref()
                .is_some_and(|services| !services.validates_effort())
        {
            for option in &mut menu.options {
                option.fact = "the provider chooses · /effort NAME requests a level".into();
            }
        }
        self.state.selector = Some(menu);
    }

    /// The terminal reported its background, which only Auto follows.
    pub(in crate::tui) fn terminal_background(&mut self, light: bool) {
        self.light_terminal = light;
        self.apply_theme();
    }

    pub(in crate::tui) fn apply_theme(&mut self) {
        let light = match self.config.settings.theme {
            Theme::Auto => self.light_terminal,
            Theme::Dark => false,
            Theme::Light => true,
        };
        if theme::set_light(light) {
            self.renderer.repaint();
        }
    }
}
