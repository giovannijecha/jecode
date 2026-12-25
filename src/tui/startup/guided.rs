use crate::{
    auth::{Account, AccountStore},
    backend::{self, Services},
    cli::Selection,
    effort::Effort,
    mode::Mode,
    redact::Redactor,
    tui::{
        App, Decoded, Feedback, Kind,
        jobs::{CatalogPurpose, Job, ResultValue},
        selector::{Choice, Purpose, Selector},
        view::opening,
    },
};

/// The back stack owns each previous filter and focus. No pending selection
/// changes the saved defaults, live agent or draft before the last Enter.
pub(in crate::tui) struct Setup {
    launch: Selection,
    previous: Vec<Selector>,
    key: String,
    account: Option<String>,
    services: Option<Services>,
    model: String,
    effort: Effort,
}

impl App {
    pub(in crate::tui) fn start_setup(&mut self, launch: Selection) {
        self.setup = Some(Setup {
            launch,
            previous: Vec::new(),
            key: String::new(),
            account: None,
            services: None,
            model: String::new(),
            effort: Effort::Default,
        });
        self.state.selector = Some(opening::providers());
    }

    pub(in crate::tui) fn setup_input(&mut self, input: Decoded) -> bool {
        let mut setup = self.setup.take().unwrap();
        let result = setup.input(self, input);
        match result {
            Ok(true) => return false,
            Err(error) => setup.error(self, &error),
            _ => {}
        }
        self.setup = Some(setup);
        self.exit_requested
    }

    pub(in crate::tui) fn poll_setup(&mut self) -> bool {
        let dirty = self.poll_auth_updates();
        if !self.job.as_ref().is_some_and(Job::finished) {
            return dirty;
        }
        let mut setup = self.setup.take().unwrap();
        self.auth_updates = None;
        self.auth_browser_url = None;
        let result = self
            .job
            .take()
            .unwrap()
            .finish()
            .and_then(|result| setup.completed(self, result));
        if let Err(error) = result {
            if matches!(
                self.state.selector.as_ref().map(|menu| &menu.purpose),
                Some(Purpose::Loading)
            ) {
                self.state.selector = setup.previous.pop();
            }
            setup.error(self, &error);
        }
        self.setup = Some(setup);
        true
    }
}

impl Setup {
    fn error(&self, app: &mut App, error: &str) {
        let message = Redactor::new(self.key.clone()).text(error);
        let message = match &self.services {
            Some(services) => services.redact(&message),
            None => message,
        };
        app.state.setup_error = Some(app.archive.redactor.text(&message));
    }

    fn input(&mut self, app: &mut App, input: Decoded) -> Result<bool, String> {
        let provider_tab = matches!(&input, Decoded::Key(key)
            if key.code == 9 && !key.ctrl() && !key.alt() && !key.shift())
            && app
                .state
                .selector
                .as_ref()
                .is_some_and(|menu| matches!(menu.purpose, Purpose::Models { .. }));
        match input {
            Decoded::Key(key) if key.ctrl() && key.code == 81 => app.exit_requested = true,
            Decoded::Key(key) if provider_tab || key.code == 27 || key.ctrl() && key.code == 67 => {
                if provider_tab {
                    self.previous.truncate(1);
                }
                app.job = None;
                app.auth_updates = None;
                app.auth_browser_url = None;
                app.state.clear_notice();
                app.state.setup_error = None;
                app.state.selector = self.previous.pop();
                if self.previous.is_empty() {
                    self.key.clear();
                    self.services = None;
                    self.account = None;
                    app.catalog.clear();
                }
                if app.state.selector.is_none() {
                    app.state.notify(Feedback::result(
                        Kind::Warning,
                        "Setup incomplete · Enter restart · Ctrl+Q quit",
                    ));
                }
            }
            Decoded::Key(key) if key.code == 13 && !key.ctrl() && !key.alt() && !key.shift() => {
                app.state.clear_notice();
                app.state.setup_error = None;
                if app.state.selector.is_none() {
                    app.state.selector = Some(opening::providers());
                } else if app.job.is_none() {
                    return self.next(app);
                }
            }
            Decoded::Error => return Err("Input too long · Try again".into()),
            _ if app.job.is_some() || app.state.selector.is_none() => {}
            input => {
                let menu = app.state.selector.as_mut().unwrap();
                match input {
                    Decoded::Scroll(n) => {
                        for _ in 0..n.unsigned_abs().min(30) {
                            menu.move_selection(n < 0);
                        }
                    }
                    Decoded::Key(key) if matches!(key.code, 38 | 40) => {
                        menu.move_selection(key.code == 38)
                    }
                    Decoded::Key(key) if matches!(key.code, 33 | 34) => {
                        let page = app.state.height.saturating_sub(6).max(1);
                        menu.selected = if key.code == 33 {
                            menu.selected.saturating_sub(page)
                        } else {
                            (menu.selected + page).min(menu.filtered.len().saturating_sub(1))
                        };
                    }
                    Decoded::Key(key) => {
                        let before = menu.editor.text.len();
                        if menu.editor.key(key) && menu.editor.text.len() != before {
                            menu.refresh();
                        }
                    }
                    Decoded::Text(text) | Decoded::Paste(text) => {
                        if !menu.editor.insert(&text) {
                            return Err("Input too long · Try again".into());
                        }
                        menu.refresh();
                    }
                    Decoded::Error => unreachable!(),
                }
            }
        }
        Ok(false)
    }

    fn accounts(app: &App) -> AccountStore {
        AccountStore::new(
            app.config.store.path().parent().unwrap().to_path_buf(),
            app.auth_provider,
        )
    }

    fn account_menu(app: &mut App) -> Result<Selector, String> {
        app.auth_accounts = Self::accounts(app).accounts()?;
        let menu = Selector::accounts(app.auth_provider, &app.auth_accounts, None);
        let name = backend::info(app.auth_provider).unwrap().name;
        Ok(opening::stage(menu, 2, &format!("Sign in · {name}")))
    }

    fn next(&mut self, app: &mut App) -> Result<bool, String> {
        let menu = app.state.selector.as_mut().unwrap();
        if let Purpose::Key(id) = menu.purpose {
            let key = menu.editor.text.trim().to_owned();
            menu.editor = Default::default();
            if key.is_empty() && self.services.is_some() {
                self.load_models(app);
                return Ok(false);
            }
            self.key = key;
            self.services = None;
            let services = Services::for_backend(id, self.key.clone())?;
            app.job = Some(Job::key(services, self.key.clone()));
            self.push(
                app,
                opening::stage(
                    Selector::loading("", "Checking API key…", false),
                    2,
                    "API key",
                ),
            );
            return Ok(false);
        }
        let choice = menu.chosen();
        match choice {
            Some(Choice::Provider(id)) => {
                app.auth_provider = id;
                let provider = backend::info(id).unwrap();
                let menu = if provider.uses_api_key() {
                    opening::stage(Selector::key(id), 2, &provider.key_label())
                } else {
                    Self::account_menu(app)?
                };
                self.push(app, menu);
            }
            Some(Choice::Account(index)) if app.auth_accounts[index].enabled => {
                self.use_account(app, app.auth_accounts[index].clone())?;
            }
            Some(Choice::Account(_) | Choice::AddAccount) => {
                let existing = match choice {
                    Some(Choice::Account(index)) => Some(app.auth_accounts[index].id.clone()),
                    _ => None,
                };
                self.previous.push(app.state.selector.take().unwrap());
                app.start_sign_in(existing);
                let menu = app.state.selector.take().unwrap();
                app.state.selector = Some(opening::stage(menu, 2, "Sign in"));
            }
            Some(Choice::Model(index)) => {
                let model = app.catalog[index].clone();
                self.model = model.id.clone();
                let subject = self.model.rsplit('/').next().unwrap();
                let menu = Selector::efforts(model, false, Effort::Default);
                self.push(app, opening::stage(menu, 4, &format!("Effort · {subject}")));
            }
            Some(Choice::Effort(effort)) => {
                self.effort = effort;
                self.push(
                    app,
                    opening::stage(
                        Selector::default_mode(Mode::Inspect),
                        5,
                        "Setup · Default mode",
                    ),
                );
            }
            Some(Choice::Mode(mode)) => {
                self.commit(app, mode)?;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn push(&mut self, app: &mut App, next: Selector) {
        self.previous
            .push(app.state.selector.replace(next).unwrap());
    }

    fn use_account(&mut self, app: &mut App, account: Account) -> Result<(), String> {
        if !account.enabled {
            return Err("Account access denied · Check your plan or sign in again".into());
        }
        let session = Self::accounts(app).session(&account.id)?;
        self.services = Some(Services::for_credential(&session.credential())?);
        self.account = Some(account.id);
        self.load_models(app);
        Ok(())
    }

    fn load_models(&mut self, app: &mut App) {
        let services = self.services.clone().unwrap();
        app.job = Some(Job::catalog(
            services,
            CatalogPurpose::Models {
                defaults: true,
                id: None,
            },
        ));
        self.push(
            app,
            opening::stage(Selector::loading("", "Loading models…", false), 3, "Model"),
        );
    }

    fn completed(&mut self, app: &mut App, result: ResultValue) -> Result<(), String> {
        match result {
            ResultValue::Key(_, result) => {
                self.services = Some(result?);
                app.state.selector = self.previous.pop();
                self.load_models(app);
            }
            ResultValue::SignIn(_, result) => {
                let account = result?;
                // Back or a catalog error must offer the newly saved account,
                // not the stale Add account / reconnect row from before OAuth.
                let mut menu = Self::account_menu(app)?;
                menu.editor = self.previous.pop().unwrap().editor;
                menu.refresh();
                if let Some(index) = app
                    .auth_accounts
                    .iter()
                    .position(|row| row.identity == account.identity)
                {
                    if let Some(hit) = menu.filtered.iter().position(|hit| hit.index == index) {
                        menu.selected = hit;
                    } else {
                        menu.editor = Default::default();
                        menu.refresh();
                        menu.selected = index;
                    }
                }
                app.state.selector = Some(menu);
                self.use_account(app, account)?;
            }
            ResultValue::Catalog(_, result) => {
                let models = result?;
                if models.is_empty() {
                    return Err("No models available · Enter to retry".into());
                }
                app.catalog = models;
                let provider = backend::info(app.auth_provider).unwrap();
                let menu = Selector::models(&app.catalog, false, "");
                app.state.selector = Some(opening::stage(
                    menu,
                    3,
                    &format!("Model · {}", provider.name),
                ));
            }
            ResultValue::SignOut(_) => unreachable!(),
        }
        Ok(())
    }

    fn commit(&self, app: &mut App, mode: Mode) -> Result<(), String> {
        let services = self.services.as_ref().unwrap();
        let mut settings = app.config.settings.clone();
        settings.select_backend(services.id(), self.key.clone())?;
        settings.model = self.model.clone();
        settings.effort = self.effort;
        settings.default_mode = mode;
        let model = self.launch.model.as_ref().unwrap_or(&self.model);
        let effort = self.launch.effort.unwrap_or(if model == &self.model {
            self.effort
        } else {
            Effort::Default
        });
        if self.launch.effort.is_some()
            && services.validates_effort()
            && effort != Effort::Default
            && !app
                .catalog
                .iter()
                .any(|entry| &entry.id == model && entry.efforts.contains(&effort))
        {
            return Err(format!("{model} does not support effort {}", effort.name()));
        }
        let mut client = services.create(model.clone())?;
        client.set_effort(effort);
        app.config.store.initialize(&settings, || {
            if let Some(id) = &self.account {
                Self::accounts(app).activate(id)?;
            }
            Ok(())
        })?;
        let agent = app.agent.as_mut().unwrap();
        agent.replace_backend(client)?;
        agent.register_backend(services.clone());
        app.modes.set_default(mode);
        app.modes.set(self.launch.mode.unwrap_or(mode))?;
        app.config.settings = settings;
        app.archive = agent.archive();
        app.state.effort = effort.name().into();
        app.refresh_mode();
        app.refresh_context();
        app.state.selector = None;
        app.catalog.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
