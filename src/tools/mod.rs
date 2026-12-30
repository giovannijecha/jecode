mod access;
mod addressed;
mod arguments;
mod attachment;
pub(crate) mod coerce;
mod configuration;
pub(crate) mod discovery;
pub(crate) mod edit;
pub(crate) mod execute;
mod files;
pub mod processes;
pub(crate) mod schema;
mod temporary;
mod writes;

pub(crate) use access::AgentReference;
pub(crate) use arguments::validate_call;
pub(crate) use files::read_text_page;
pub(crate) use temporary::TemporaryLookup;
#[cfg(test)]
pub fn definitions() -> &'static Value {
    schema::definitions()
}

#[cfg(test)]
pub fn encoded_size() -> usize {
    let system = Value::object([(
        NO_BROWSER,
        Value::Bool(!crate::browser::executable_available()),
    )]);
    encoded_size_for(true, Some(&system))
}

#[cfg(test)]
pub use schema::definitions_for;
pub use schema::encoded_size_for;
pub(crate) use schema::{NO_BROWSER, advertised_definitions};

use crate::cancel::Cancellation;
#[cfg(test)]
use crate::json;
use crate::json::Value;
use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const OUTPUT_LIMIT: usize = 64 * 1024;

pub struct Execution {
    pub result: Value,
    pub change: Option<crate::file_change::Change>,
}

use crate::mode::Mode;

pub struct Tools {
    root: PathBuf,
    outputs: crate::output::Store,
    // Stop owned processes before dropping their temporary-directory aliases.
    processes: processes::Registry,
    temporary: Option<crate::scratch::Area>,
    /// Temporary areas of the agents above this one, nearest first.
    inherited_temporary: Vec<crate::scratch::Area>,
    /// This agent's collaborators, whose temporary files it can read.
    collaborators: std::sync::Arc<dyn TemporaryLookup>,
    attachments: Option<crate::attachments::Pool>,
    browsers: crate::browser::Registry,
    browser_profiles: Option<PathBuf>,
}

impl Tools {
    pub fn new(root: &Path) -> Result<Self, String> {
        let root = fs::canonicalize(root)
            .map_err(|error| format!("Invalid working directory: {error}"))?;
        if !root.is_dir() {
            return Err("The working directory must be a directory".into());
        }
        Ok(Self {
            outputs: crate::output::Store::new(
                root.join(".jecode-output"),
                crate::redact::Redactor::empty(),
            ),
            root,
            temporary: None,
            inherited_temporary: Vec::new(),
            collaborators: temporary::no_collaborators(),
            attachments: None,
            processes: processes::Registry::default(),
            browsers: crate::browser::Registry::default(),
            browser_profiles: None,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    #[cfg(test)]
    pub(crate) fn outputs(&self) -> &crate::output::Store {
        &self.outputs
    }

    // A project path needs no rewrite. Borrow the prepared call, including
    // potentially large write contents or edit lists.
    fn file_arguments<'a>(
        &self,
        arguments: &'a Value,
        create: bool,
    ) -> Result<(PathBuf, Cow<'a, Value>), String> {
        let path = required_string(arguments, "path")?;
        if let Some(reference) = AgentReference::parse(path) {
            return Err(match reference {
                AgentReference::History(_) => {
                    "Session history is read-only and must be read through the agent"
                }
                AgentReference::Skill(_) => {
                    "Personal skills are read-only and must be read through the agent"
                }
            }
            .into());
        }
        let Some(alias) = self.temporary_alias(path) else {
            return Ok((self.root.clone(), Cow::Borrowed(arguments)));
        };
        temporary::own(path)?;
        let (root, path) = self.temporary()?.file(&alias, create)?;
        Ok((root, Cow::Owned(temporary::located(arguments, &path))))
    }

    #[cfg(test)]
    pub fn execute(&self, name: &str, arguments: &str) -> Value {
        self.execute_with_cancel(name, arguments, &Cancellation::default())
    }

    #[cfg(test)]
    pub fn execute_with_cancel(
        &self,
        name: &str,
        arguments: &str,
        cancellation: &Cancellation,
    ) -> Value {
        self.execute_in(Mode::Full, name, arguments, cancellation)
            .result
    }

    #[cfg(test)]
    pub fn execute_in(
        &self,
        mode: Mode,
        name: &str,
        arguments: &str,
        cancellation: &Cancellation,
    ) -> Execution {
        match parse_test_arguments(name, arguments) {
            Ok(args) => self.execute_parsed(mode, name, &args, cancellation),
            Err(error) => Execution {
                result: Value::object([("error", Value::string(error))]),
                change: None,
            },
        }
    }

    /// Executes arguments already checked by the scheduler's `validate_call`.
    pub(crate) fn execute_parsed(
        &self,
        mode: Mode,
        name: &str,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Execution {
        let result: Result<(Value, Option<crate::file_change::Change>), String> = (|| {
            if !mode.allows(name, arguments) {
                return Ok((Mode::unavailable(name), None));
            }
            let named = arguments.get("path").and_then(Value::as_str);
            let Ok(outside) = self.file_tool_base(mode, name, named) else {
                return Ok((Mode::unavailable("Access outside the project"), None));
            };
            let base = outside.as_deref();
            match name {
                "list" | "search" if named.is_some_and(crate::output::is_reference) => {
                    // The same resolver, ownership and permission as read.
                    let reference = required_string(arguments, "path")?;
                    if name == "list" {
                        return Err("list needs a directory; an output reference names one saved stream: use read or search on it".into());
                    }
                    discovery::search_output(
                        reference,
                        &self.outputs.resolve(reference)?,
                        arguments,
                        cancellation,
                        &self.outputs.redactor(),
                    )
                    .map(|value| (value, None))
                }
                "list" | "search" => {
                    if let Some(reference) = named
                        && let Some(alias) = self.temporary_alias(reference)
                    {
                        return self
                            .discover_temporary(name, reference, &alias, arguments, cancellation)
                            .map(|value| (value, None));
                    }
                    let rebased;
                    let args = if base.is_some() {
                        rebased = self.absolute_arguments(arguments)?;
                        &rebased
                    } else {
                        arguments
                    };
                    discovery::execute_at(
                        base.unwrap_or(&self.root),
                        base.is_some(),
                        name,
                        args,
                        cancellation,
                        &self.outputs.redactor(),
                    )
                    .map(|value| (value, None))
                }
                "read" => {
                    let path = required_string(arguments, "path")?;
                    let redactor = self.outputs.redactor();
                    if attachment::is_reference(path) {
                        attachment::read(
                            self.attachments.as_ref(),
                            path,
                            arguments,
                            cancellation,
                            &redactor,
                        )
                        .map(|value| (value, None))
                    } else if crate::output::is_reference(path) {
                        files::read_page(
                            &self.outputs.resolve(path)?,
                            arguments,
                            cancellation,
                            &redactor,
                        )
                        .map(|value| (value, None))
                    } else {
                        let (root, arguments) = match outside {
                            Some(root) => (root, Cow::Owned(self.absolute_arguments(arguments)?)),
                            None => self.read_arguments(arguments)?,
                        };
                        attachment::read_file(
                            self.attachments.as_ref(),
                            &root,
                            &arguments,
                            cancellation,
                            &redactor,
                        )
                        .map(|value| (value, None))
                    }
                }
                "write" | "edit" => self.change_file(name, arguments, base, cancellation),
                "execute" => {
                    let context = execute::Context {
                        root: &self.root,
                        outputs: &self.outputs,
                        temporary: self.temporary.as_ref(),
                        processes: &self.processes,
                    };
                    execute::execute(context, arguments, cancellation).map(|value| (value, None))
                }
                "process" => self
                    .processes
                    .execute(arguments, cancellation, &self.outputs.redactor())
                    .map(|value| (value, None)),
                "web" => crate::web::execute_with_redactor(
                    self.temporary()?,
                    arguments,
                    cancellation,
                    &self.outputs.redactor(),
                )
                .map(|value| (value, None)),
                "browser" => self
                    .browser(arguments, cancellation)
                    .map(|value| (value, None)),
                _ => Err(format!("Unknown tool: {name}")),
            }
        })();
        let (result, change) =
            result.unwrap_or_else(|error| (Value::object([("error", Value::string(error))]), None));
        Execution { result, change }
    }

    fn browser(&self, arguments: &Value, cancellation: &Cancellation) -> Result<Value, String> {
        let mut result = self.browsers.execute_with_redactor(
            self.temporary()?,
            self.browser_profiles.as_deref(),
            arguments,
            cancellation,
            &self.outputs.redactor(),
        )?;
        if let Some(pool) = self.attachments.as_ref()
            && let Some(path) = result
                .get("screenshot_path")
                .and_then(Value::as_str)
                .map(str::to_owned)
        {
            let arguments = Value::object([("path", Value::string(path))]);
            let (root, arguments) = self.file_arguments(&arguments, false)?;
            let attachment = attachment::read_file(
                Some(pool),
                &root,
                &arguments,
                cancellation,
                &self.outputs.redactor(),
            )?;
            if let (Value::Object(result), Value::Object(attachment)) = (&mut result, attachment) {
                result.extend(attachment);
            }
        }
        Ok(result)
    }
}

/// Direct tool tests bypass the scheduler, not its argument checks.
#[cfg(test)]
pub(crate) fn parse_test_arguments(name: &str, raw: &str) -> Result<Value, String> {
    let arguments = json::parse(raw)?;
    validate_call(name, &arguments)?;
    Ok(arguments)
}

pub(crate) fn required_string<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} must be a string"))
}

pub(crate) fn optional_number(
    arguments: &Value,
    name: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(default);
    };
    let number = value
        .as_usize()
        .ok_or_else(|| format!("{name} must be an integer"))?;
    if !(min..=max).contains(&number) {
        return Err(format!("{name} must be between {min} and {max}"));
    }
    Ok(number)
}

/// A page size: a larger request gets a full page and the next offset, never
/// a refusal that makes the model send the call again.
pub(crate) fn page_limit(
    arguments: &Value,
    name: &str,
    default: usize,
    max: usize,
) -> Result<usize, String> {
    Ok(optional_number(arguments, name, default, 1, usize::MAX)?.min(max))
}

#[cfg(test)]
mod local_read_tests;
#[cfg(test)]
mod tests;
