use super::required_string;
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::process;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[cfg(test)]
mod budget_tests;
#[cfg(all(test, windows))]
mod windows_tests;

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
    let text = required_string(arguments, "command")?;
    if text.trim().is_empty() {
        return Err("command must not be empty".into());
    }
    if text.contains('\0') {
        return Err("command must not contain NUL characters".into());
    }
    let command = command(context.root, text, context.temporary, arguments)?;
    execute_command(context, arguments, cancellation, command, None, text)
}

/// Shared output and process lifecycle for Bash and direct executable calls.
pub(super) fn execute_command(
    context: Context<'_>,
    arguments: &Value,
    cancellation: &Cancellation,
    mut command: Command,
    input: Option<Vec<u8>>,
    label: &str,
) -> Result<Value, String> {
    let Context {
        outputs, processes, ..
    } = context;
    let wait = super::processes::wait_argument(arguments)?;
    let output_limit = super::processes::output_limit(arguments)?;
    let timeout = timeout_argument(arguments)?;
    let updates = processes.monitor_updates(arguments)?;
    let mut logs = outputs.create()?;
    if let Some(updates) = &updates {
        updates.attach(&mut logs.stdout, &mut logs.stderr);
    }
    let stdout_ref = logs.stdout_ref;
    let stderr_ref = logs.stderr_ref;
    let streams = streams(outputs, [&stdout_ref, &stderr_ref])?;
    let started = match process::start_logged_input(
        &mut command,
        input,
        cancellation,
        [logs.stdout, logs.stderr],
    ) {
        Ok(started) => started,
        Err(error) if !error.started => return Err(error.message),
        Err(error) => return Ok(unknown_outcome(&error.message, [stdout_ref, stderr_ref])),
    };
    let launched = processes.adopt(
        label,
        streams,
        started,
        super::processes::Adoption {
            updates,
            timeout,
            wait: wait.unwrap_or_else(|| processes.default_wait()),
            foreground: wait.is_none(),
            output_limit,
            cancellation,
        },
    );
    match launched {
        super::processes::Launched::Report(report) => report,
        super::processes::Launched::Finished(outcome) => Ok(finished(
            outputs,
            &outcome,
            output_limit,
            [stdout_ref, stderr_ref],
        )),
    }
}

/// The result of a command that ended within its foreground wait: previews
/// of both streams from the complete saved output.
fn finished(
    outputs: &crate::output::Store,
    outcome: &super::processes::Outcome,
    output_limit: usize,
    [stdout_ref, stderr_ref]: [String; 2],
) -> Value {
    if !outcome.supervised {
        return Value::object([
            (
                "error",
                Value::string(outcome.error.as_deref().unwrap_or_default()),
            ),
            ("outcome", Value::string("unknown")),
            ("stdout_file", Value::string(stdout_ref)),
            ("stderr_file", Value::string(stderr_ref)),
        ]);
    }
    let mut encoding_hint = false;
    let previews = (|| {
        Ok::<_, String>((
            preview(
                &outputs.resolve(&stdout_ref)?,
                output_limit,
                &mut encoding_hint,
            )?,
            preview(
                &outputs.resolve(&stderr_ref)?,
                output_limit,
                &mut encoding_hint,
            )?,
        ))
    })();
    let ((stdout, stdout_truncated), (stderr, stderr_truncated)) = match previews {
        Ok(previews) => previews,
        Err(error) => return unknown_outcome(&error, [stdout_ref, stderr_ref]),
    };
    let truncated = stdout_truncated || stderr_truncated;
    let mut result = Value::object([
        ("stdout", Value::string(stdout)),
        ("stderr", Value::string(stderr)),
        (
            "exit_code",
            outcome.exit_code.map_or(Value::Null, Value::number),
        ),
        ("timed_out", Value::Bool(outcome.status == "timed_out")),
        ("truncated", Value::Bool(truncated)),
        ("cancelled", Value::Bool(outcome.status == "stopped")),
        ("stdout_bytes", Value::number(outcome.stdout_bytes)),
        ("stderr_bytes", Value::number(outcome.stderr_bytes)),
        ("stdout_truncated", Value::Bool(stdout_truncated)),
        ("stderr_truncated", Value::Bool(stderr_truncated)),
        ("output_limit_bytes", Value::number(output_limit)),
        ("stdout_file", Value::string(stdout_ref)),
        ("stderr_file", Value::string(stderr_ref)),
    ]);
    if let Value::Object(fields) = &mut result {
        if encoding_hint {
            fields.insert("encoding_hint".into(), Value::string(ENCODING_HINT));
        }
        if let Some(error) = &outcome.error {
            fields.insert("outcome".into(), Value::string("unknown"));
            fields.insert("error".into(), Value::string(error));
        }
        // A timeout or stop that ended descendants after their root exited.
        if outcome.status != "exited"
            && let Some(root) = &outcome.root
        {
            fields.extend(super::processes::root_fields(root));
        }
    }
    result
}

pub(super) fn timeout_argument(arguments: &Value) -> Result<Option<Duration>, String> {
    arguments
        .get("timeout_seconds")
        .map(|value| {
            value
                .as_usize()
                .filter(|value| *value > 0)
                .map(|value| Duration::from_secs(value as u64))
                .ok_or_else(|| "timeout_seconds must be a positive integer".to_string())
        })
        .transpose()
}

pub(super) fn streams(
    outputs: &crate::output::Store,
    references: [&str; 2],
) -> Result<[super::processes::Stream; 2], String> {
    let make = |reference: &str| -> Result<super::processes::Stream, String> {
        Ok(super::processes::Stream {
            path: outputs.resolve(reference)?,
            reference: reference.to_owned(),
        })
    };
    Ok([make(references[0])?, make(references[1])?])
}

pub(super) const ENCODING_HINT: &str = "Preview contains NUL or invalid UTF-8. For Windows text, read the output: reference with encoding utf-16le or windows-1252.";

pub(super) fn preview_text<'a>(bytes: &'a [u8], hint: &mut bool) -> std::borrow::Cow<'a, str> {
    let text = String::from_utf8_lossy(bytes);
    *hint |= matches!(text, std::borrow::Cow::Owned(_)) || bytes.contains(&0);
    text
}

/// Reads only the model preview from the completed, redacted output file.
fn preview(path: &Path, limit: usize, hint: &mut bool) -> Result<(String, bool), String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let length = file.metadata().map_err(|error| error.to_string())?.len();
    if length <= limit as u64 {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        return Ok((preview_text(&bytes, hint).into_owned(), false));
    }
    let head_length = limit.div_ceil(2);
    let tail_length = limit / 2;
    let mut head = vec![0; head_length];
    let mut tail = vec![0; tail_length];
    file.read_exact(&mut head)
        .map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(length - tail_length as u64))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut tail)
        .map_err(|error| error.to_string())?;
    let head_end = match std::str::from_utf8(&head) {
        Ok(_) => head.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(_) => head.len(),
    };
    let tail_start = tail.iter().take_while(|byte| **byte & 0xC0 == 0x80).count();
    let omitted = length - head_end as u64 - (tail.len() - tail_start) as u64;
    Ok((
        format!(
            "{}\n[... {omitted} saved bytes omitted; read the output file for the complete stream ...]\n{}",
            preview_text(&head[..head_end], hint),
            preview_text(&tail[tail_start..], hint)
        ),
        true,
    ))
}

fn unknown_outcome(message: &str, [stdout_ref, stderr_ref]: [String; 2]) -> Value {
    Value::object([
        (
            "error",
            Value::string(format!(
                "The command started but its result or output could not be retained: {message}. Execution may already have changed the workspace; inspect it before repeating the command."
            )),
        ),
        ("outcome", Value::string("unknown")),
        ("stdout_file", Value::string(stdout_ref)),
        ("stderr_file", Value::string(stderr_ref)),
    ])
}

fn command(
    root: &Path,
    text: &str,
    temporary: Option<&crate::scratch::Area>,
    arguments: &Value,
) -> Result<Command, String> {
    let cwd = super::exec::working_directory(root, arguments)?;
    let mut command = crate::shell::command(text)?;
    command
        .current_dir(cwd)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("JECODE_TMP")
        .env("TERM", "dumb");
    crate::redact::isolate_environment(&mut command);
    super::exec::apply_env(&mut command, arguments)?;
    if let Some(temporary) = temporary {
        temporary.export(&mut command)?;
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;
    use std::time::Instant;

    fn execute(
        root: &Path,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        let outputs =
            crate::output::Store::new(root.join("logs"), crate::redact::Redactor::empty());
        let processes = crate::tools::processes::Registry::default();
        super::execute(
            Context {
                root,
                outputs: &outputs,
                temporary: None,
                processes: &processes,
            },
            arguments,
            cancellation,
        )
    }

    fn run(root: &Path, text: &str, timeout: usize) -> Value {
        execute(
            root,
            &Value::object([
                ("command", Value::string(text)),
                ("timeout_seconds", Value::number(timeout)),
            ]),
            &Cancellation::default(),
        )
        .unwrap()
    }

    #[test]
    fn captures_both_streams_exit_code_and_working_directory() {
        let directory = Directory::new();
        std::fs::write(directory.path().join("fixture.txt"), "fixture").unwrap();
        let result = run(
            directory.path(),
            "cat fixture.txt; printf 'problem' >&2; exit 7",
            10,
        );
        assert_eq!(result.get("stdout").unwrap().as_str(), Some("fixture"));
        assert_eq!(result.get("stderr").unwrap().as_str(), Some("problem"));
        assert_eq!(result.get("exit_code").unwrap().as_usize(), Some(7));
        assert_eq!(result.get("timed_out"), Some(&Value::Bool(false)));
    }

    #[test]
    fn drains_large_output_without_unbounded_capture() {
        let directory = Directory::new();
        let result = run(
            directory.path(),
            "printf '%70000s' x; printf '%70000s' y >&2",
            10,
        );
        assert_eq!(
            result.get("output_limit_bytes"),
            Some(&Value::number(
                crate::tools::processes::DEFAULT_OUTPUT_LIMIT
            ))
        );
        assert!(
            result
                .get("stdout")
                .unwrap()
                .as_str()
                .unwrap()
                .contains("saved bytes omitted")
        );
        assert!(
            result
                .get("stderr")
                .unwrap()
                .as_str()
                .unwrap()
                .contains("saved bytes omitted")
        );
        assert_eq!(result.get("truncated"), Some(&Value::Bool(true)));
        assert_eq!(result.get("stdout_bytes"), Some(&Value::number(70000)));
        assert_eq!(result.get("stderr_bytes"), Some(&Value::number(70000)));
        assert_eq!(result.get("stdout_truncated"), Some(&Value::Bool(true)));
        assert_eq!(result.get("exit_code").unwrap().as_usize(), Some(0));
    }

    #[test]
    fn foreground_command_times_out_and_returns_partial_output() {
        let directory = Directory::new();
        let started = Instant::now();
        let result = run(directory.path(), "printf 'started'; sleep 10", 1);
        assert!(started.elapsed() < Duration::from_secs(6));
        assert_eq!(
            result.get("stdout").and_then(Value::as_str),
            Some("started"),
            "{result:?}"
        );
        assert_eq!(result.get("timed_out"), Some(&Value::Bool(true)));
    }

    #[test]
    fn shell_does_not_inherit_the_api_key_or_startup_script() {
        let directory = Directory::new();
        let command = command(directory.path(), "true", None, &Value::object([])).unwrap();
        for variable in ["OPENROUTER_API_KEY", "BASH_ENV", "ENV"] {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == variable && value.is_none())
            );
        }
        let result = run(
            directory.path(),
            "printf '%s' \"${OPENROUTER_API_KEY-unset}\"",
            10,
        );
        assert_eq!(result.get("stdout").unwrap().as_str(), Some("unset"));
    }

    #[test]
    fn cancellation_stops_a_foreground_command_and_keeps_partial_output() {
        let directory = Directory::new();
        let cancellation = Cancellation::default();
        let signal = cancellation.clone();
        let marker = directory.path().join("started-marker");
        let logs = directory.path().join("logs");
        let worker = std::thread::spawn(move || {
            let started = Instant::now();
            let output_ready = || {
                marker.exists()
                    && std::fs::read_dir(&logs).is_ok_and(|entries| {
                        entries.flatten().any(|entry| {
                            entry.path().extension().is_some_and(|ext| ext == "stdout")
                                && std::fs::read(entry.path())
                                    .is_ok_and(|bytes| bytes == b"started")
                        })
                    })
            };
            while !output_ready() && started.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let observed = output_ready();
            signal.cancel();
            observed
        });
        let started = Instant::now();
        let result = execute(
            directory.path(),
            &Value::object([(
                "command",
                Value::string("printf 'started'; : > started-marker; sleep 20"),
            )]),
            &cancellation,
        )
        .unwrap();
        assert!(
            worker.join().unwrap(),
            "command output was not captured within 8 seconds"
        );
        assert!(started.elapsed() < Duration::from_secs(6));
        assert_eq!(
            result.get("stdout").and_then(Value::as_str),
            Some("started"),
            "{result:?}"
        );
        assert_eq!(result.get("cancelled"), Some(&Value::Bool(true)));
        assert_eq!(result.get("timed_out"), Some(&Value::Bool(false)));
    }

    #[test]
    fn bash_command_supports_cwd_and_env_and_rejects_mixed_or_retired_exec_calls() {
        let directory = Directory::new();
        let nested = directory.path().join("sub");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("marker.txt"), "nested").unwrap();
        let tools = crate::tools::Tools::new(directory.path()).unwrap();
        let result = tools.execute(
            "bash",
            &Value::object([
                (
                    "command",
                    Value::string("cat marker.txt; printf ':%s' \"$CUSTOM_VAR\""),
                ),
                ("cwd", Value::string("sub")),
                ("env", Value::object([("CUSTOM_VAR", Value::string("ok"))])),
                ("timeout_seconds", Value::number(10)),
            ])
            .encode(),
        );
        assert_eq!(
            result.get("stdout").and_then(Value::as_str),
            Some("nested:ok")
        );
        assert_eq!(result.get("exit_code").and_then(Value::as_usize), Some(0));

        let both = tools.execute("bash", r#"{"command":"true","executable":"true"}"#);
        assert!(
            both.get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("not both"))
        );

        let neither = tools.execute("bash", "{}");
        assert!(
            neither
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("command or executable"))
        );

        let mixed = tools.execute("bash", r#"{"command":"true","tty":true}"#);
        assert!(
            mixed
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("require executable"))
        );

        let retired = tools.execute("exec", r#"{"executable":"true"}"#);
        assert!(
            retired
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("merged into bash"))
        );
    }
}
