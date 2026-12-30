//! Direct native program execution with literal arguments and no command shell.

use super::required_string;
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::process;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[cfg(test)]
mod tests;

pub(super) struct Context<'a> {
    pub root: &'a Path,
    pub outputs: &'a crate::output::Store,
    pub temporary: Option<&'a crate::scratch::Area>,
    pub processes: &'a super::processes::Registry,
}

pub(super) fn execute(
    context: Context<'_>,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    let wait = super::processes::wait_argument(arguments)?;
    let (mut command, label) = build_command(context.root, context.temporary, arguments)?;
    let logs = context.outputs.create()?;
    let stdout_ref = logs.stdout_ref;
    let stderr_ref = logs.stderr_ref;
    let streams = [
        super::processes::Stream {
            path: context.outputs.resolve(&stdout_ref)?,
            reference: stdout_ref.clone(),
        },
        super::processes::Stream {
            path: context.outputs.resolve(&stderr_ref)?,
            reference: stderr_ref.clone(),
        },
    ];
    let started =
        match process::start_logged(&mut command, cancellation, [logs.stdout, logs.stderr]) {
            Ok(started) => started,
            Err(error) if !error.started => return Err(error.message),
            Err(error) => return Ok(unknown_outcome(&error.message, [stdout_ref, stderr_ref])),
        };
    let foreground = wait.is_none();
    let wait = wait.unwrap_or_else(|| context.processes.default_wait());
    context
        .processes
        .adopt(&label, streams, started, wait, foreground, cancellation)
}

fn build_command(
    root: &Path,
    temporary: Option<&crate::scratch::Area>,
    arguments: &Value,
) -> Result<(Command, String), String> {
    let raw_executable = required_string(arguments, "executable")?;
    if raw_executable.trim().is_empty() {
        return Err("executable must not be empty".into());
    }
    if raw_executable.contains('\0') {
        return Err("executable must not contain NUL characters".into());
    }
    let raw_args = match arguments.get("args") {
        None => Vec::new(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "args must contain only strings".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("args must be a list of strings".into()),
    };
    if raw_args.iter().any(|argument| argument.contains('\0')) {
        return Err("args must not contain NUL characters".into());
    }
    let cwd = working_directory(root, temporary, arguments)?;
    let executable = resolve_word(raw_executable, temporary)?;
    let args: Vec<String> = raw_args
        .iter()
        .map(|arg| resolve_word(arg, temporary))
        .collect::<Result<Vec<_>, _>>()?;
    let program = Path::new(&executable);
    if !program.is_absolute()
        && (program.has_root() || matches!(program.components().next(), Some(Component::Prefix(_))))
    {
        return Err("executable must be an absolute or cwd-relative path or a PATH name".into());
    }
    let program = if program.is_absolute() {
        program.to_path_buf()
    } else if program
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty())
    {
        cwd.join(program)
    } else {
        PathBuf::from(program)
    };
    let mut command = Command::new(program);
    command.args(&args).current_dir(cwd);
    crate::redact::isolate_environment(&mut command);
    apply_env(&mut command, arguments)?;
    if let Some(temporary) = temporary {
        temporary.export(&mut command)?;
    }
    Ok((command, label(arguments)))
}

fn resolve_word(word: &str, temporary: Option<&crate::scratch::Area>) -> Result<String, String> {
    let Some(alias) = word.strip_prefix("tmp:") else {
        return Ok(word.to_owned());
    };
    let area = temporary.ok_or("Session temporary storage is unavailable")?;
    let root = area.ensure()?;
    if alias.is_empty() {
        return Ok(crate::disk::plain(&root));
    }
    let (_, path) = area.file(alias, true)?;
    Ok(crate::disk::plain(&path))
}

fn apply_env(command: &mut Command, arguments: &Value) -> Result<(), String> {
    if let Some(value) = arguments.get("env") {
        let Value::Object(env) = value else {
            return Err("env must be an object of string values".into());
        };
        for (name, value) in env {
            if name.is_empty() || name.contains('=') || name.contains('\0') {
                return Err("env contains an invalid variable name".into());
            }
            let Some(value) = value.as_str() else {
                return Err(format!("env.{name} must be a string"));
            };
            if value.contains('\0') {
                return Err(format!("env.{name} must not contain NUL characters"));
            }
            command.env(name, value);
        }
    }
    Ok(())
}

pub(crate) fn label(arguments: &Value) -> String {
    let executable = arguments
        .get("executable")
        .and_then(Value::as_str)
        .unwrap_or("invalid arguments");
    match arguments.get("args").and_then(Value::as_array) {
        Some(args) if !args.is_empty() => {
            format!("{executable} {}", Value::Array(args.to_vec()).encode())
        }
        _ => executable.into(),
    }
}

/// The canonical working directory: workspace-relative, `tmp:`, or absolute (Full).
fn working_directory(
    root: &Path,
    temporary: Option<&crate::scratch::Area>,
    arguments: &Value,
) -> Result<PathBuf, String> {
    let cwd = match arguments.get("cwd") {
        None => root.to_path_buf(),
        Some(Value::String(path)) if !path.is_empty() => {
            if let Some(alias) = path.strip_prefix("tmp:") {
                let area = temporary.ok_or("Session temporary storage is unavailable")?;
                let tmp_root = area.ensure()?;
                if alias.is_empty() {
                    tmp_root
                } else {
                    area.file(alias, false)?.1
                }
            } else {
                let path = Path::new(path);
                if path.is_absolute() {
                    path.to_path_buf()
                } else if path.has_root()
                    || matches!(path.components().next(), Some(Component::Prefix(_)))
                {
                    return Err("cwd must be a workspace-relative, tmp: or absolute path".into());
                } else {
                    root.join(path)
                }
            }
        }
        Some(_) => return Err("cwd must be a nonempty directory path".into()),
    };
    let cwd = std::fs::canonicalize(&cwd)
        .map_err(|error| format!("Invalid cwd {}: {error}", cwd.display()))?;
    if !cwd.is_dir() {
        return Err(format!("cwd must be a directory: {}", cwd.display()));
    }
    Ok(cwd)
}

fn unknown_outcome(message: &str, [stdout_ref, stderr_ref]: [String; 2]) -> Value {
    let empty_stream = |reference: String| {
        Value::object([
            ("reference", Value::string(reference)),
            ("stored_bytes", Value::number(0usize)),
            ("final", Value::Bool(false)),
            ("next", Value::number(0usize)),
            ("head", Value::string("")),
        ])
    };
    Value::object([
        ("status", Value::string("unknown")),
        (
            "error",
            Value::string(format!(
                "The command started but its result or output could not be retained: {message}. Execution may already have changed the workspace; inspect it before repeating the command."
            )),
        ),
        ("stdout", empty_stream(stdout_ref)),
        ("stderr", empty_stream(stderr_ref)),
    ])
}
