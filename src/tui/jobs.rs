use crate::{
    backend::{Model, Services},
    cancel::Cancellation,
    effort::Effort,
};
use std::thread::{self, JoinHandle};

pub enum CatalogPurpose {
    Models {
        id: Option<String>,
    },
    Effort {
        model: String,
        effort: Option<Effort>,
    },
}

pub enum ResultValue {
    Catalog(CatalogPurpose, Result<Vec<Model>, String>),
}

pub struct Job {
    task: Option<JoinHandle<ResultValue>>,
    cancellation: Cancellation,
}

impl Job {
    pub fn catalog(services: Services, purpose: CatalogPurpose) -> Self {
        let cancellation = Cancellation::default();
        let token = cancellation.clone();
        Self {
            task: Some(thread::spawn(move || {
                ResultValue::Catalog(purpose, services.with_cancellation(token).catalog())
            })),
            cancellation,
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
            .map_err(|_| "Catalog worker failed".into())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            self.cancellation.cancel();
            let _ = task.join();
        }
    }
}
