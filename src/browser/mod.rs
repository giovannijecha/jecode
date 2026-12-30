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
use crate::redact::Redactor;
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

fn connect_browser(port: u16) -> Result<transport::Cdp, String> {
    let version = transport::http_get(port, "/json/version")?;
    let url = version
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .ok_or("Browser DevTools endpoint unavailable")?;
    transport::Cdp::connect(url)
}

fn optional_str<'a>(arguments: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match arguments.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("browser {key} must be a string")),
    }
}

fn select_browser(browsers: &[Entry], arguments: &Value) -> Result<usize, String> {
    if let Some(id) = optional_str(arguments, "browser_id")? {
        browsers.iter().position(|entry| entry.id == id)
    } else {
        browsers.len().checked_sub(1)
    }
    .ok_or_else(|| "Browser session not found; call open first".into())
}

impl Browser {
    fn stop(&mut self) -> Result<(), String> {
        let mut closed = false;
        if self.supervisor.is_some()
            && self.port != 0
            && let Ok(mut connection) = connect_browser(self.port)
        {
            let _ = connection.call(
                "Browser.close",
                Value::object([]),
                &Cancellation::default(),
                Duration::from_secs(2),
            );
            closed = true;
        }
        let mut outcome = Ok(());
        if let Some(supervisor) = self.supervisor.take() {
            if closed {
                let until = Instant::now() + Duration::from_secs(2);
                while !supervisor.is_finished() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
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
    #[cfg(test)]
    pub fn execute(
        &self,
        area: &Area,
        profiles: Option<&Path>,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        self.execute_with_redactor(area, profiles, arguments, cancellation, &Redactor::empty())
    }

    pub fn execute_with_redactor(
        &self,
        area: &Area,
        profiles: Option<&Path>,
        arguments: &Value,
        cancellation: &Cancellation,
        redactor: &Redactor,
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
            let visible = match arguments.get("visible") {
                None => false,
                Some(Value::Bool(value)) => *value,
                _ => return Err("browser visible must be a boolean".into()),
            };
            let name = optional_str(arguments, "profile")?;
            let url = optional_str(arguments, "url")?;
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
            let profile_name = name.map(str::to_owned);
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
            if let Some(url) = url {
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
                ("url", Value::string(url.unwrap_or("about:blank"))),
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
                let selected = select_browser(&browsers, arguments)?;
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
            let selected = select_browser(&browsers, arguments)?;
            Arc::clone(&browsers[selected].browser)
        };
        let mut browser = session.lock().map_err(|_| "Browser session lock failed")?;
        actions::execute_with_redactor(
            &mut browser,
            area,
            action,
            arguments,
            cancellation,
            redactor,
        )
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
