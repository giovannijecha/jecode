pub mod commands;
pub(crate) mod delete;

use crate::config::{Settings, Store};

pub struct SessionConfig {
    pub store: Store,
    pub settings: Settings,
}
