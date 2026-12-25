use super::{
    App, Feedback, Kind,
    held::Deferred,
    jobs::Job,
    selector::{Badge, Choice, Purpose, Selector},
};
use crate::auth::{AccountStore, Credential, SignInUpdate};
use crate::backend::Services;
use std::{path::PathBuf, sync::mpsc};

mod models;

pub(super) fn usage_url(provider: &str) -> &'static str {
    if provider == "anthropic" {
        "https://claude.ai/settings/usage"
    } else {
        "https://chatgpt.com/settings/usage"
    }
}

impl App {
    pub(super) fn sync_account_credentials(
        &mut self,
        provider: &'static str,
    ) -> Result<(), String> {
        if self.agent.is_none() {
            self.defer(Deferred::Credentials(provider));
            return Ok(());
        }
        let store = AccountStore::new(self.home(), provider);
        let redactor = store.redactor()?;
        let services = store
            .active()?
            .map(|session| Services::for_credential(&Credential::account(session)))
            .transpose()?;
        let agent = self.agent.as_mut().unwrap();
        agent.include_credentials(redactor);
        if let Some(services) = services {
            agent.register_backend(services);
        }
        self.archive = agent.archive();
        Ok(())
    }

    pub(super) fn provider_account_detail(&self, services: &Services) -> Option<String> {
        if !matches!(services.id(), "openai" | "anthropic") {
            return None;
        }
        let identity = services.account()?;
        let provider = services.id();
        let (plan, name) = if provider == "anthropic" {
            ("Claude", "Claude")
        } else {
            ("ChatGPT", "ChatGPT")
        };
        match AccountStore::new(self.home(), provider).accounts() {
            Ok(accounts) => Some(
                accounts
                    .into_iter()
                    .find(|account| account.identity == identity)
                    .map_or_else(
                        || format!("{name} account unavailable"),
                        |account| {
                            let detail = if account.detail.is_empty() {
                                &account.label
                            } else {
                                &account.detail
                            };
                            if account.enabled {
                                format!("Using {plan} plan · {detail}")
                            } else {
                                format!("{name} account signed out · {detail}")
                            }
                        },
                    ),
            ),
            Err(error) => Some(format!("{name} account unavailable · {error}")),
        }
    }

    fn home(&self) -> PathBuf {
        self.config
            .store
            .path()
            .parent()
            .expect("configuration directory")
            .to_path_buf()
    }

    pub(super) fn open_access(&mut self) {
        let configured = crate::backend::available()
            .iter()
            .filter(|provider| provider.uses_api_key())
            .map(|provider| {
                (
                    provider.id,
                    self.config
                        .settings
                        .credential_for(provider.id)
                        .is_some_and(|key| !key.is_empty()),
                )
            })
            .collect::<Vec<_>>();
        let counts = ["openai", "anthropic"].map(|provider| {
            AccountStore::new(self.home(), provider)
                .accounts()
                .ok()
                .map(|accounts| accounts.len())
        });
        self.state.selector = Some(Selector::access_methods(&configured, counts));
    }

    pub(super) fn open_accounts(&mut self) {
        let store = AccountStore::new(self.home(), self.auth_provider);
        match store.accounts().and_then(|accounts| {
            let active = store
                .active()?
                .map(|session| session.account())
                .transpose()?
                .map(|account| account.id);
            Ok((accounts, active))
        }) {
            Ok((accounts, active)) => {
                self.auth_accounts = accounts;
                self.state.selector = Some(Selector::accounts(
                    self.auth_provider,
                    &self.auth_accounts,
                    active.as_deref(),
                ));
            }
            Err(error) => {
                self.open_access();
                self.warn(&error);
            }
        }
    }

    pub(super) fn open_accounts_for(&mut self, provider: &'static str) {
        self.auth_provider = provider;
        self.open_accounts();
    }

    pub(super) fn activate_account(&mut self, index: usize) {
        let Some(account) = self.auth_accounts.get(index).cloned() else {
            return;
        };
        let detail = if account.detail.is_empty() {
            account.label.clone()
        } else {
            account.detail.clone()
        };
        if !account.enabled {
            self.start_sign_in(Some(account.id.clone()));
            return;
        }
        let store = AccountStore::new(self.home(), self.auth_provider);
        match store
            .activate(&account.id)
            .and_then(|()| self.sync_account_credentials(self.auth_provider))
        {
            Ok(()) => {
                let facts = self.facts();
                let switch = facts.backend_id == self.auth_provider
                    && facts.services.account() != Some(account.identity);
                drop(facts);
                // Keep the selected account and filter in place, including when
                // activating a non-first row. Refresh just the active marker.
                if let Some(menu) = &mut self.state.selector {
                    for row in &mut menu.options {
                        if row.choice == Choice::Account(index) {
                            row.badge = Some(Badge::Current);
                        } else if row.badge == Some(Badge::Current) {
                            row.badge = None;
                        }
                    }
                }
                let provider_name = if self.auth_provider == "anthropic" {
                    "Anthropic"
                } else {
                    "OpenAI"
                };
                let plan_name = if self.auth_provider == "anthropic" {
                    "Claude"
                } else {
                    "ChatGPT"
                };
                self.state.clear_notice();
                self.state.notify(Feedback::result(
                    Kind::Notice,
                    format!(
                        "{provider_name} account selected · {detail} · Using your {plan_name} plan"
                    ),
                ));
                if switch {
                    match self
                        .config
                        .settings
                        .services(&self.home(), self.auth_provider)
                    {
                        Ok(services) => {
                            self.auth_model_switch = true;
                            self.load_catalog_for(
                                super::jobs::CatalogPurpose::Models {
                                    defaults: false,
                                    id: None,
                                },
                                services,
                            )
                        }
                        Err(error) => self.warn(&error),
                    }
                }
            }
            Err(error) => self.warn(&error),
        }
    }

    pub(super) fn start_sign_out(&mut self, index: usize) {
        let Some(account) = self.auth_accounts.get(index) else {
            return;
        };
        let account_id = account.id.clone();
        self.state.selector = Some(Selector::loading(
            "Sign out",
            "Removing saved credentials…",
            false,
        ));
        self.auth_signing_out = true;
        self.job = Some(Job::sign_out(self.home(), self.auth_provider, account_id));
    }

    pub(super) fn finish_sign_out(&mut self, result: Result<Option<String>, String>) {
        self.auth_signing_out = false;
        self.open_accounts();
        match result {
            Ok(warning) => {
                self.refresh_context();
                let mut notice = "Signed out · saved credentials removed".to_string();
                let kind = if let Some(warning) = warning {
                    notice.push_str(&format!(" · {warning}"));
                    Kind::Warning
                } else {
                    Kind::Notice
                };
                self.state
                    .notify(Feedback::result(kind, self.archive.redactor.text(&notice)));
            }
            Err(error) => self.warn(&error),
        }
    }

    pub(super) fn start_sign_in(&mut self, existing: Option<String>) {
        let (sender, receiver) = mpsc::channel();
        self.auth_updates = Some(receiver);
        self.auth_browser_url = None;
        let (title, parent) = if self.auth_provider == "anthropic" {
            ("Continue with Claude", "Anthropic")
        } else {
            ("Continue with ChatGPT", "OpenAI")
        };
        let mut menu = Selector::loading(title, "Starting sign-in…", false);
        menu.parent = Some(parent);
        self.state.selector = Some(menu);
        self.job = Some(Job::sign_in(
            self.home(),
            self.auth_provider,
            existing,
            sender,
        ));
    }

    pub(super) fn poll_auth_updates(&mut self) -> bool {
        let mut dirty = false;
        let updates: Vec<_> = self
            .auth_updates
            .as_ref()
            .map(|receiver| receiver.try_iter().collect())
            .unwrap_or_default();
        for update in updates {
            if let Some(menu) = &mut self.state.selector {
                match update {
                    SignInUpdate::Browser(url) => {
                        self.auth_browser_url = Some(url.clone());
                        menu.message = format!("Open in browser: {url}");
                    }
                    SignInUpdate::Waiting => {
                        let plan = if self.auth_provider == "anthropic" {
                            "Claude"
                        } else {
                            "ChatGPT"
                        };
                        menu.message = match &self.auth_browser_url {
                            Some(url) => {
                                format!("Waiting for {plan} sign-in… · Open in browser: {url}")
                            }
                            None => format!("Waiting for {plan} sign-in… · Esc cancels"),
                        }
                    }
                }
                dirty = true;
            }
        }
        dirty
    }

    pub(super) fn finish_sign_in(
        &mut self,
        provider: &'static str,
        result: Result<crate::auth::Account, String>,
    ) {
        self.auth_updates = None;
        self.auth_browser_url = None;
        let result = result.and_then(|account| {
            if account.enabled {
                AccountStore::new(self.home(), provider)
                    .activate(&account.id)
                    .map(|()| true)
            } else {
                Ok(false)
            }
        });
        let result =
            result.and_then(|enabled| self.sync_account_credentials(provider).map(|()| enabled));
        if self.auth_provider == provider {
            self.open_accounts();
        }
        self.state.clear_notice();
        match result {
            Ok(true) => {
                let notice = if provider == "anthropic" {
                    "Connected Anthropic · Using your Claude plan"
                } else {
                    "Connected OpenAI · Using your ChatGPT plan"
                };
                self.state.notify(Feedback::result(
                    Kind::Notice,
                    notice,
                ));
                if let Ok(services) = self.config.settings.services(&self.home(), provider) {
                    self.offer_connected_models(services);
                }
            }
            Ok(false) => self.state.notify(Feedback::result(Kind::Warning,
                if provider == "anthropic" {
                    "Signed in, but Claude plan access was not granted · check your plan or sign in again"
                } else {
                    "Signed in, but ChatGPT plan access was not granted · check your plan or sign in again"
                },
            )),
            Err(error) => self.warn(&error),
        }
    }

    pub(super) fn offer_connected_models(&mut self, services: Services) {
        let facts = self.facts();
        let offer = facts.needs_configuration
            || (facts.backend_id == services.id()
                && services.account() != facts.services.account());
        drop(facts);
        if offer {
            self.auth_model_switch = matches!(services.id(), "openai" | "anthropic");
            self.load_catalog_for(
                super::jobs::CatalogPurpose::Models {
                    defaults: !self.config.settings.has_model(),
                    id: None,
                },
                services,
            );
        }
    }

    pub(super) fn manage_usage(&mut self) {
        let url = usage_url(self.auth_provider);
        let opened = if cfg!(test) {
            Ok(())
        } else {
            crate::auth::open_browser(url)
        };
        match opened {
            Ok(()) => self.state.notify(Feedback::result(
                Kind::Notice,
                format!("Manage usage · {url}"),
            )),
            Err(error) => self.warn(&format!("{error}: {url}")),
        }
    }

    pub(super) fn close_provider_panel(&mut self) -> bool {
        let Some(menu) = self.state.selector.as_ref() else {
            return false;
        };
        match &menu.purpose {
            Purpose::Accounts => self.open_access(),
            Purpose::Access => self.return_to_settings(),
            Purpose::Key(_) => self.open_access(),
            Purpose::Loading if self.auth_signing_out => return true,
            Purpose::Loading if self.auth_model_switch => {
                drop(self.job.take());
                self.auth_model_switch = false;
                self.open_accounts();
            }
            Purpose::Models { .. } if self.auth_model_switch => {
                self.auth_model_switch = false;
                self.open_accounts();
            }
            Purpose::Loading if self.auth_updates.is_some() => {
                self.auth_updates = None;
                self.auth_browser_url = None;
                drop(self.job.take());
                self.open_accounts();
                self.state
                    .notify(Feedback::result(Kind::Warning, "Sign-in cancelled"));
            }
            _ => return false,
        }
        true
    }
}
