use crate::auth::{Account, AccountStore, SignInUpdate};
use crate::{
    backend::{Model, Services},
    cancel::Cancellation,
    effort::Effort,
};
use std::thread::{self, JoinHandle};
use std::{path::PathBuf, sync::mpsc::Sender};

pub enum CatalogPurpose {
    Models {
        defaults: bool,
        id: Option<String>,
    },
    Effort {
        defaults: bool,
        model: String,
        effort: Option<Effort>,
    },
}
pub enum ResultValue {
    Catalog(CatalogPurpose, Result<Vec<Model>, String>),
    Key(String, Result<Services, String>),
    SignIn(&'static str, Result<Account, String>),
    SignOut(Result<Option<String>, String>),
}
pub struct Job {
    task: Option<JoinHandle<ResultValue>>,
    cancellation: Cancellation,
    detach_on_cancel: bool,
}

impl Job {
    pub fn catalog(services: Services, purpose: CatalogPurpose) -> Self {
        Self::start(move |cancellation| {
            ResultValue::Catalog(purpose, services.with_cancellation(cancellation).catalog())
        })
    }
    pub fn key(services: Services, key: String) -> Self {
        Self::start(move |cancellation| {
            let result = services
                .clone()
                .with_cancellation(cancellation)
                .check_credential();
            ResultValue::Key(key, result.map(|()| services))
        })
    }
    pub fn sign_in(
        home: PathBuf,
        provider: &'static str,
        existing: Option<String>,
        updates: Sender<SignInUpdate>,
    ) -> Self {
        let mut job = Self::start(move |cancellation| {
            let store = AccountStore::new(home, provider);
            let result = store
                .sign_in(existing.as_deref(), cancellation, &mut |update| {
                    updates
                        .send(update)
                        .map_err(|_| "Sign-in cancelled".to_string())
                })
                .and_then(|session| session.account());
            ResultValue::SignIn(provider, result)
        });
        job.detach_on_cancel = true;
        job
    }
    pub fn sign_out(home: PathBuf, provider: &'static str, account_id: String) -> Self {
        Self::start(move |cancellation| {
            let store = AccountStore::new(home, provider);
            let result = store
                .session(&account_id)
                .and_then(|session| session.sign_out(&cancellation));
            ResultValue::SignOut(result)
        })
    }
    fn start(work: impl FnOnce(Cancellation) -> ResultValue + Send + 'static) -> Self {
        let cancellation = Cancellation::default();
        let token = cancellation.clone();
        Self {
            task: Some(thread::spawn(move || work(token))),
            cancellation,
            detach_on_cancel: false,
        }
    }
    pub fn finished(&self) -> bool {
        self.task.as_ref().unwrap().is_finished()
    }
    pub fn finish(mut self) -> Result<ResultValue, String> {
        self.task
            .take()
            .unwrap()
            .join()
            .map_err(|_| "Settings worker failed".into())
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            self.cancellation.cancel();
            if !self.detach_on_cancel {
                let _ = task.join();
            }
        }
    }
}
