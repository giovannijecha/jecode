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
        match input {
            Decoded::Key(key) if key.ctrl() && key.code == 81 => app.exit_requested = true,
            Decoded::Key(key) if key.code == 27 || key.ctrl() && key.code == 67 => {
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
                        if menu.editor.key(key) {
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
                    app.auth_accounts = Self::accounts(app).accounts()?;
                    let menu = Selector::accounts(id, &app.auth_accounts, None);
                    opening::stage(menu, 2, &format!("Sign in · {}", provider.name))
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
                app.state.selector = self.previous.pop();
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
        // Never switch an existing profile when saving the defaults fails.
        // If activation fails, restore the previous settings and report any
        // failure of that compensating write as well.
        app.config.store.save(&settings)?;
        if let Some(id) = &self.account
            && let Err(error) = Self::accounts(app).activate(id)
        {
            if let Err(restore) = app.config.store.save(&app.config.settings) {
                return Err(format!(
                    "{error} · Could not restore previous settings: {restore}"
                ));
            }
            return Err(error);
        }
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
mod tests {
    use super::*;
    use crate::{
        backend::unconfigured,
        config::{Settings, Store},
        json::Value,
        session::SessionConfig,
        test_support::{Directory, HttpFixture},
        tools::Tools,
        tui::{Agent, terminal::Key},
    };
    fn press(app: &mut App, code: u16) {
        app.input(Decoded::Key(Key {
            code,
            modifiers: 0,
            character: 0,
        }))
        .unwrap();
    }

    #[test]
    fn defaults_are_staged_until_mode_and_activated_without_a_prompt() {
        let directory = Directory::new();
        let agent = Agent::with_backend(
            unconfigured::client("openrouter", None, None, "No configured provider".into()),
            Tools::new(directory.path()).unwrap(),
        );
        let config = SessionConfig {
            store: Store::new(directory.path().join("home")),
            settings: Settings::unconfigured(),
        };
        let mut app = App::new(agent, config, None);
        app.start_setup(Default::default());
        app.input(Decoded::Text("router".into())).unwrap();
        press(&mut app, 13);
        let catalog = crate::json::parse(
            r#"{"data":[{"id":"fixture/chosen","supported_parameters":["tools"]}]}"#,
        )
        .unwrap();
        let fixture = HttpFixture::new(vec![
            (200, Value::object([("data", Value::object([]))])),
            (200, catalog),
        ]);
        let key = "isolated-fixture-key".to_owned();
        let setup = app.setup.as_mut().unwrap();
        setup.key = key.clone();
        setup.previous.push(app.state.selector.take().unwrap());
        app.job = Some(Job::key(Services::fixture(&fixture.endpoint), key.clone()));
        let start = std::time::Instant::now();
        while app.job.is_some() {
            app.poll_setup();
            assert!(start.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.input(Decoded::Text("chosen".into())).unwrap();
        for step in [3, 4, 5] {
            assert!(!app.config.store.path().exists());
            let menu = app.state.selector.as_ref().unwrap();
            assert!(
                menu.title.starts_with(&format!("{step}/5")),
                "{}",
                menu.title
            );
            if step < 5 {
                press(&mut app, 13);
            }
        }
        press(&mut app, 27);
        press(&mut app, 27);
        assert_eq!(app.state.selector.as_ref().unwrap().editor.text, "chosen");
        press(&mut app, 13);
        press(&mut app, 13);
        app.input(Decoded::Text("full".into())).unwrap();
        assert!(!app.config.store.path().exists());
        press(&mut app, 13);
        assert!(app.setup.is_none());
        assert!(app.state.selector.is_none());
        assert!(app.state.items.is_empty());
        assert!(app.state.notice.is_none());
        assert_eq!(app.archive.model, "fixture/chosen");
        assert_eq!(app.modes.current(), Mode::Full);
        let saved = app.config.store.load().unwrap().unwrap();
        assert_eq!(saved.api_key, key);
        assert_eq!(saved.model, "fixture/chosen");
        assert_eq!(saved.default_mode, Mode::Full);
        assert_eq!(fixture.finish().len(), 2);
    }
}
