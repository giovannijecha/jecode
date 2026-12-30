//! While a turn holds the agent, menus read what they show from a snapshot
//! taken when the turn started, and the choices made meanwhile wait here
//! until the turn returns the agent.

use super::{App, Kind};
use crate::{agent::Agent, backend::Services, effort::Effort};
use std::borrow::Cow;

/// What the menus read about the conversation's agent.
#[derive(Clone)]
pub(super) struct Facts {
    pub backend_id: &'static str,
    pub services: Services,
    pub needs_configuration: bool,
    pub has_model: bool,
    pub model: String,
    pub effort: Effort,
}

impl Facts {
    fn of(agent: &Agent) -> Self {
        Self {
            backend_id: agent.backend_id(),
            services: agent.services(),
            needs_configuration: agent.needs_configuration(),
            has_model: agent.has_model(),
            model: agent.model().into(),
            effort: agent.effort(),
        }
    }
}

/// A choice made during a turn, applied in order once the agent returns.
pub(super) enum Deferred {
    Model {
        model: String,
        effort: Effort,
        services: Option<Services>,
    },
}

impl App {
    /// Takes the agent for a turn, keeping what the menus read meanwhile.
    pub(super) fn hold(&mut self) -> Agent {
        // The observer cannot follow a conversation change once the agent is gone.
        self.sync_process_observer();
        let agent = self.agent.take().expect("agent available");
        self.held = Some(Facts::of(&agent));
        agent
    }

    pub(super) fn facts(&self) -> Cow<'_, Facts> {
        match (&self.agent, &self.held) {
            (Some(agent), _) => Cow::Owned(Facts::of(agent)),
            (None, Some(held)) => Cow::Borrowed(held),
            (None, None) => unreachable!("menus open while the agent or its snapshot is here"),
        }
    }

    /// Waits for the turn, or applies at once when the agent is here.
    pub(super) fn defer(&mut self, change: Deferred) {
        if let Some(held) = &mut self.held {
            let Deferred::Model {
                model,
                effort,
                services,
            } = &change;
            if let Some(services) = services {
                held.backend_id = services.id();
                held.services = services.clone();
                held.needs_configuration = false;
            }
            model.clone_into(&mut held.model);
            held.effort = *effort;
        }
        self.deferred.push(change);
        if self.agent.is_some() {
            self.apply_deferred();
        }
    }

    /// Applies the choices made during the turn that just returned the agent.
    pub(super) fn apply_deferred(&mut self) {
        self.held = None;
        for change in std::mem::take(&mut self.deferred) {
            let Deferred::Model {
                model,
                effort,
                services,
            } = change;
            let result = self.switch_model(model, effort, services);
            self.record("/model", result);
        }
    }

    /// A conversation change applied after the turn, as its own command row.
    fn record(&mut self, command: &str, result: Result<String, String>) {
        self.local_start(command);
        match result {
            Ok(message) => self.local_finish_change(Kind::Notice, &message),
            Err(error) => self.local_finish(Kind::Error, &error),
        }
    }
}

pub(super) fn selection(provider: Option<&str>, model: &str, effort: Effort) -> String {
    let model = match provider {
        Some(provider) => format!("{provider} / {model}"),
        None => model.to_owned(),
    };
    format!("{model} ({})", effort.name())
}
