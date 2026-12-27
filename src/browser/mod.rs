//! Dedicated local Chromium sessions controlled through the DevTools protocol.
mod actions;
mod keyboard;
#[cfg(test)]
mod keyboard_live_tests;
#[cfg(test)]
mod keyboard_tests;
mod launch;
#[cfg(test)]
mod live_tests;
mod logs;
#[cfg(test)]
mod logs_tests;
#[cfg(test)]
mod recovery_tests;
mod snapshot;
#[cfg(test)]
mod tests;
mod transport;
mod viewport;
mod wait;
#[cfg(test)]
mod wait_tests;

use crate::cancel::Cancellation;
use crate::json::Value;
use crate::scratch::Area;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

static NEXT_BROWSER: AtomicU64 = AtomicU64::new(1);

pub(crate) fn executable_available() -> bool {
    launch::find_browser().is_ok()
}

struct Entry {
    id: String,
    profile_name: Option<String>,
    browser: Arc<Mutex<Browser>>,
}

#[derive(Default)]
pub struct Registry {
    browsers: Mutex<Vec<Entry>>,
}

struct Browser {
    supervisor: Option<JoinHandle<Result<crate::process::Output, String>>>,
    lifetime: Cancellation,
    profile: PathBuf,
    lease: Option<launch::ProfileLease>,
    port: u16,
    tabs: BTreeMap<String, transport::Cdp>,
    /// Requested page viewports, reapplied when a tab connection is recreated.
    viewports: BTreeMap<String, (u32, u32)>,
    id: String,
}

impl Browser {
    fn stop(&mut self) -> Result<(), String> {
        if self.supervisor.is_some()
            && self.port != 0
            && let Ok(version) = transport::http_get(self.port, "/json/version")
            && let Some(url) = version.get("webSocketDebuggerUrl").and_then(Value::as_str)
            && let Ok(mut connection) = transport::Cdp::connect(url)
        {
            let _ = connection.call(
                "Browser.close",
                Value::object([]),
                &Cancellation::default(),
                std::time::Duration::from_secs(2),
            );
        }
        let mut outcome = Ok(());
        if let Some(supervisor) = self.supervisor.take() {
            let until = Instant::now() + Duration::from_secs(2);
            while !supervisor.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !supervisor.is_finished() {
                self.lifetime.cancel();
            }
            outcome = supervisor
                .join()
                .map_err(|_| "Browser process supervisor panicked".to_string())?
                .and_then(|output| output.input_error.map_or(Ok(()), Err));
            if outcome.as_ref().is_err_and(|e| e == "Operation cancelled") {
                outcome = Ok(());
            }
        }
        self.tabs.clear();
        self.viewports.clear();
        self.lease.take();
        self.port = 0;
        outcome
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl Registry {
    pub fn execute(
        &self,
        area: &Area,
        profiles: Option<&Path>,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .ok_or("browser action is required")?;
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        if action == "open" {
            let viewport = viewport::requested(arguments)?;
            let visible = matches!(arguments.get("visible"), Some(Value::Bool(true)));
            let name = arguments.get("profile").and_then(Value::as_str);
            if let Some(name) = name {
                let browsers = self
                    .browsers
                    .lock()
                    .map_err(|_| "Browser registry lock failed")?;
                if browsers
                    .iter()
                    .any(|entry| entry.profile_name.as_deref() == Some(name))
                {
                    return Err("Browser profile is already open".into());
                }
            }
            let mut browser = launch::start(area, profiles, name, visible, cancellation)?;
            browser.id = format!(
                "browser-{}-{}",
                std::process::id(),
                NEXT_BROWSER.fetch_add(1, Ordering::Relaxed)
            );
            let id = browser.id.clone();
            let profile_name = browser
                .profile
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_owned);
            let tabs = actions::list_tabs(&browser)?;
            let tab_id = tabs
                .first()
                .and_then(|t| t.get("tab_id"))
                .and_then(Value::as_str)
                .ok_or("Browser has no page target")?
                .to_string();
            // The viewport applies before navigation, so the page loads at size.
            let measured = viewport
                .map(|size| {
                    viewport::apply(
                        &mut browser,
                        &tab_id,
                        size,
                        cancellation,
                        actions::DEFAULT_TIMEOUT,
                    )
                })
                .transpose()?;
            if let Some(url) = arguments.get("url").and_then(Value::as_str) {
                actions::navigate(&mut browser, &tab_id, url, cancellation)?;
            }
            {
                let mut browsers = self
                    .browsers
                    .lock()
                    .map_err(|_| "Browser registry lock failed")?;
                if name.is_some()
                    && browsers
                        .iter()
                        .any(|entry| entry.profile_name.as_deref() == name)
                {
                    drop(browsers);
                    let _ = browser.stop();
                    return Err("Browser profile is already open".into());
                }
                browsers.push(Entry {
                    id: id.clone(),
                    profile_name,
                    browser: Arc::new(Mutex::new(browser)),
                });
            }
            let mut result = Value::object([
                ("browser_id", Value::string(id)),
                ("tab_id", Value::string(tab_id)),
                (
                    "url",
                    arguments
                        .get("url")
                        .cloned()
                        .unwrap_or(Value::string("about:blank")),
                ),
            ]);
            if let (Some(measured), Value::Object(fields)) = (measured, &mut result) {
                fields.insert("viewport".into(), measured);
            }
            return Ok(result);
        }
        if action == "stop" {
            let entry = {
                let mut browsers = self
                    .browsers
                    .lock()
                    .map_err(|_| "Browser registry lock failed")?;
                let selected =
                    if let Some(id) = arguments.get("browser_id").and_then(Value::as_str) {
                        browsers.iter().position(|entry| entry.id == id)
                    } else {
                        browsers.len().checked_sub(1)
                    }
                    .ok_or("Browser session not found; call open first")?;
                browsers.remove(selected)
            };
            let mut browser = entry
                .browser
                .lock()
                .map_err(|_| "Browser session lock failed")?;
            browser.stop()?;
            return Ok(Value::object([("closed", Value::Bool(true))]));
        }
        let session = {
            let browsers = self
                .browsers
                .lock()
                .map_err(|_| "Browser registry lock failed")?;
            let selected = if let Some(id) = arguments.get("browser_id").and_then(Value::as_str) {
                browsers.iter().position(|entry| entry.id == id)
            } else {
                browsers.len().checked_sub(1)
            }
            .ok_or("Browser session not found; call open first")?;
            Arc::clone(&browsers[selected].browser)
        };
        let mut browser = session.lock().map_err(|_| "Browser session lock failed")?;
        actions::execute(&mut browser, area, action, arguments, cancellation)
    }

    pub fn stop_all(&self) {
        let entries = match self.browsers.lock() {
            Ok(mut browsers) => std::mem::take(&mut *browsers),
            Err(_) => return,
        };
        for entry in entries {
            if let Ok(mut browser) = entry.browser.lock() {
                let _ = browser.stop();
            }
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.stop_all();
    }
}
