use crate::{json::Value, mode::Mode};
mod inspect;
pub(crate) const INSPECT: &str = "jecode_inspect";
use std::sync::OnceLock;
mod collaboration;
mod web;
mod work;

pub(crate) const NO_BROWSER: &str = "jecode_no_browser";

/// The complete applicable schema, also used to parse previously recorded calls.
pub fn definitions_for(delegation: bool) -> &'static Value {
    &catalog(delegation, true, Mode::Full).0
}

pub(crate) fn advertised_definitions(delegation: bool, system: Option<&Value>) -> &'static Value {
    &advertised(delegation, system).0
}

pub fn encoded_size_for(delegation: bool, system: Option<&Value>) -> usize {
    advertised(delegation, system).1
}

fn advertised(delegation: bool, system: Option<&Value>) -> &'static (Value, usize) {
    // An unmarked system message was created with the complete catalog. Keep
    // its prefix stable even if the host's executable availability has changed.
    let browser = system.and_then(|value| value.get(NO_BROWSER)) != Some(&Value::Bool(true));
    let mode = if system.and_then(|s| s.get(INSPECT)) == Some(&Value::Bool(true)) {
        Mode::Inspect
    } else {
        Mode::Full
    };
    catalog(delegation, browser, mode)
}

fn catalog(delegation: bool, browser: bool, mode: Mode) -> &'static (Value, usize) {
    static FULL: OnceLock<(Value, usize)> = OnceLock::new();
    static WITHOUT_BROWSER: OnceLock<(Value, usize)> = OnceLock::new();
    static CHILD: OnceLock<(Value, usize)> = OnceLock::new();
    static CHILD_WITHOUT_BROWSER: OnceLock<(Value, usize)> = OnceLock::new();
    static ANALYSIS: OnceLock<(Value, usize)> = OnceLock::new();
    static CHILD_ANALYSIS: OnceLock<(Value, usize)> = OnceLock::new();
    let slot = match (mode, delegation, browser) {
        (Mode::Inspect, true, _) => &ANALYSIS,
        (Mode::Inspect, false, _) => &CHILD_ANALYSIS,
        (Mode::Full, true, true) => &FULL,
        (Mode::Full, true, false) => &WITHOUT_BROWSER,
        (Mode::Full, false, true) => &CHILD,
        (Mode::Full, false, false) => &CHILD_WITHOUT_BROWSER,
    };
    slot.get_or_init(|| {
        let value = build_definitions(delegation, browser && mode == Mode::Full, mode);
        let size = value.encode().len();
        (value, size)
    })
}

pub(super) fn definitions() -> &'static Value {
    &catalog(true, true, Mode::Full).0
}

#[cfg(test)]
fn encoded_size() -> usize {
    catalog(true, true, Mode::Full).1
}

fn string() -> Value {
    Value::object([("type", Value::string("string"))])
}

fn integer(min: usize, max: Option<usize>) -> Value {
    let mut value = Value::object([
        ("type", Value::string("integer")),
        ("minimum", Value::number(min)),
    ]);
    if let Some(max) = max
        && let Value::Object(fields) = &mut value
    {
        fields.insert("maximum".into(), Value::number(max));
    }
    value
}

fn notify() -> Value {
    Value::object([
        ("type", Value::string("object")),
        (
            "properties",
            Value::object([
                ("contains", strings()),
                ("prefix", string()),
                (
                    "stream",
                    Value::object([
                        ("type", Value::string("string")),
                        (
                            "enum",
                            Value::Array(["stdout", "stderr", "both"].map(Value::string).into()),
                        ),
                    ]),
                ),
            ]),
        ),
        ("additionalProperties", Value::Bool(false)),
    ])
}

fn boolean() -> Value {
    Value::object([("type", Value::string("boolean"))])
}

fn strings() -> Value {
    Value::object([("type", Value::string("array")), ("items", string())])
}

/// An edit's ordered replacements.
fn replacements() -> Value {
    Value::object([
        ("type", Value::string("array")),
        ("minItems", Value::number(1)),
        (
            "items",
            Value::object([
                ("type", Value::string("object")),
                (
                    "properties",
                    Value::object([("old_text", string()), ("new_text", string())]),
                ),
                (
                    "required",
                    Value::Array(["old_text", "new_text"].map(Value::string).into()),
                ),
                ("additionalProperties", Value::Bool(false)),
            ]),
        ),
    ])
}

fn build_definitions(delegation: bool, browser: bool, mode: Mode) -> Value {
    let mut tools = base_definitions(browser);
    if !browser {
        tools.retain(|tool| tool.get("name").and_then(Value::as_str) != Some("browser"));
    }
    tools.extend(super::discovery::definitions());
    if delegation {
        tools.push(collaboration::definition());
    }
    let steps_index = tools
        .iter()
        .filter(|tool| mode.offers(tool.get("name").and_then(Value::as_str).unwrap()))
        .count();
    tools.push(work::todo());
    if delegation {
        tools.push(work::ask_user());
    }
    if mode == Mode::Inspect {
        inspect::limit(&mut tools);
    }
    let mut steps = work::steps(&tools);
    if mode == Mode::Inspect {
        inspect::describe_steps(&mut steps);
    }
    tools.insert(steps_index, steps);
    Value::Array(tools)
}

pub(super) fn tool(
    name: &str,
    description: &str,
    mut properties: Value,
    required: &[&str],
) -> Value {
    if let Value::Object(fields) = &mut properties {
        fields.insert("parallel".into(), boolean());
    }
    Value::object([
        ("name", Value::string(name)),
        ("description", Value::string(description)),
        (
            "parameters",
            Value::object([
                ("type", Value::string("object")),
                ("properties", properties),
                (
                    "required",
                    Value::Array(required.iter().map(|name| Value::string(*name)).collect()),
                ),
                ("additionalProperties", Value::Bool(false)),
            ]),
        ),
    ])
}

pub(crate) fn routine(
    name: &str,
    description: &str,
    mut properties: Value,
    required: &[&str],
) -> Value {
    let Value::Object(fields) = &mut properties else {
        unreachable!()
    };
    fields.insert("work".into(), string());
    fields.insert("description".into(), string());
    tool(name, description, properties, required)
}

fn base_definitions(browser: bool) -> Vec<Value> {
    vec![
        routine(
            "read",
            concat!(
                "Read a UTF-8 file by path. Use paths for several files (default windows, per-file results in order; Inspect rejects the batch for a path outside its scope). Read overflow via result_file with offset and limit. ",
                "UTF-8: offset 1, limit 200 (max 2000), 64 KiB/page. Continue with next_offset, or use next_byte_offset as byte_offset for split lines. byte_offset overrides offset and omits line numbers. total_lines at EOF in line mode. ",
                "Use a single path for images/PDFs: detected by content, shown next request, saved as attachment:ID independent of source. Paging does not crop. ",
                "Refs: tmp:relative/path; skill:name[/file] (default SKILL.md); attachment:ID (text, media or path); output:SESSION:ID:stdout or :stderr (also older output:ID refs; only a single output stream accepts encoding, repeat per page; offsets count saved bytes). ",
                "history:INDEX (zero-based original message), history:requests (ordered user requests), history:memory (summary), history:processes (outcomes). Withdrawn input excluded. History, skills, attachments and output survive compaction/resume. If context_truncated, read history_reference in small pages.",
            ),
            Value::object([
                ("path", string()),
                (
                    "paths",
                    Value::object([
                        ("type", Value::string("array")),
                        ("minItems", Value::number(1)),
                        ("items", string()),
                    ]),
                ),
                ("offset", integer(1, None)),
                ("limit", integer(1, None)),
                ("byte_offset", integer(0, None)),
                (
                    "encoding",
                    Value::object([
                        ("type", Value::string("string")),
                        (
                            "enum",
                            Value::Array(
                                ["utf-8", "utf-16le", "windows-1252"]
                                    .map(Value::string)
                                    .into(),
                            ),
                        ),
                    ]),
                ),
            ]),
            &[],
        ),
        tool(
            "write",
            "Create or replace a complete UTF-8 file and missing parent directories. Use tmp:relative/path for disposable scripts and one-off verification, project paths for deliverables.",
            Value::object([("path", string()), ("content", string())]),
            &["path", "content"],
        ),
        tool(
            "edit",
            concat!(
                "Edit a UTF-8 project or tmp: file with path and ordered edits, or files of {path, edits} for multiple files. Each nonempty old_text must match exactly once after prior edits, including whitespace and line endings. ",
                "Atomic per file: missing or ambiguous matches leave that file unchanged. Results in order; retry only failed files.",
            ),
            Value::object([
                ("path", string()),
                ("edits", replacements()),
                (
                    "files",
                    Value::object([
                        ("type", Value::string("array")),
                        ("minItems", Value::number(1)),
                        (
                            "items",
                            Value::object([
                                ("type", Value::string("object")),
                                (
                                    "properties",
                                    Value::object([("path", string()), ("edits", replacements())]),
                                ),
                                (
                                    "required",
                                    Value::Array(["path", "edits"].map(Value::string).into()),
                                ),
                                ("additionalProperties", Value::Bool(false)),
                            ]),
                        ),
                    ]),
                ),
            ]),
            &[],
        ),
        routine(
            "bash",
            concat!(
                "Run Jecode's built-in command language in the project directory on any host. No persistent shell state; stdin closed. Installed programs receive literal argv. ",
                "Quotes, $variables, ${variable:-default}, ;, newlines, &&, ||, pipes, for/while/until, if, { ...; }, redirects incl. 2>&1 and &>, here-documents, * ? [...] globs. ",
                "Built-ins: cat, cd, command -v, cp, echo, env, export, grep, head, ls, mkdir, mktemp, mv, printenv, printf, pwd, rm, seq, sleep, tail, test, touch, tr -d, wc -l/-c. ",
                "break [N] exits N loops (default 1) within this shell only. Standalone unquoted <(command) saves stdout to a file argument first; >(command) and unsupported syntax fail before execution. ",
                "Quote \"$JECODE_TMP\" for session temporary storage (also TMPDIR, TEMP, TMP). Shell & creates no separate process_id. ",
                "Omit wait_ms to wait up to 10 seconds for final status, byte counts, head/tail previews and saved refs. Interrupting this default wait stops execution. If still running at 10 seconds, returns yielded:true, process_id and the next output window. ",
                "Explicit wait_ms uses the process_id form; interruption ends only the wait. Early root exit reports root_process (pid, exit_code) and waiting_for while descendants run. Use process to poll or stop.",
            ),
            Value::object([
                ("command", string()),
                (
                    "timeout_seconds",
                    Value::object([
                        ("type", Value::string("integer")),
                        ("minimum", Value::number(1)),
                        (
                            "description",
                            Value::string(
                                "Seconds from launch, independent of wait_ms; omitted means no deadline.",
                            ),
                        ),
                    ]),
                ),
                (
                    "wait_ms",
                    Value::object([
                        ("type", Value::string("integer")),
                        ("minimum", Value::number(0)),
                        (
                            "description",
                            Value::string(
                                "Initial wait in milliseconds; does not end the process.",
                            ),
                        ),
                    ]),
                ),
                ("output_limit_bytes", integer(1, None)),
                ("notify", notify()),
            ]),
            &["command"],
        ),
        routine(
            "process",
            concat!(
                "Manage conversation processes. For bash, exec and process, output_limit_bytes defaults to 16 KiB per stream (max 256 KiB); full logs stay saved. list: IDs, status, elapsed time, commands and output refs. poll waits up to wait_ms (default 0) for the next unread window; root exit also ends the wait. ",
                "output_mode:tail skips to newest unread bytes and reports skipped bytes. Poll until drained or read saved refs with byte_offset. exit_code only after exit. ",
                "wait_cancelled or moved_to_background ends the wait, not execution. stop terminates the tree; poll if stopping. ",
                "watch with notify adds or replaces a live filter; unwatch removes it. Only the user can unmute. ",
                "TTY: write text or one key, resize cols/rows, interrupt for Ctrl+C. Text segments are confirmed in order by the control pipe, not the command. Unconfirmed input may arrive; later bytes are withheld, no retries. Inspect before resending.",
            ),
            Value::object([
                (
                    "action",
                    Value::object([
                        ("type", Value::string("string")),
                        (
                            "enum",
                            Value::Array(
                                [
                                    "list",
                                    "poll",
                                    "stop",
                                    "write",
                                    "resize",
                                    "interrupt",
                                    "watch",
                                    "unwatch",
                                ]
                                .map(Value::string)
                                .into(),
                            ),
                        ),
                    ]),
                ),
                ("process_id", string()),
                ("notify", notify()),
                ("text", string()),
                (
                    "key",
                    Value::object([
                        ("type", Value::string("string")),
                        (
                            "enum",
                            Value::Array(
                                [
                                    "Enter",
                                    "Tab",
                                    "Escape",
                                    "Backspace",
                                    "Up",
                                    "Down",
                                    "Left",
                                    "Right",
                                    "Home",
                                    "End",
                                    "Delete",
                                    "Ctrl+C",
                                    "Ctrl+D",
                                    "Ctrl+Z",
                                ]
                                .map(Value::string)
                                .into(),
                            ),
                        ),
                    ]),
                ),
                ("cols", integer(1, Some(1000))),
                ("rows", integer(1, Some(1000))),
                ("wait_ms", integer(0, None)),
                ("output_limit_bytes", integer(1, None)),
                (
                    "output_mode",
                    Value::object([
                        ("type", Value::string("string")),
                        (
                            "enum",
                            Value::Array(["next", "tail"].map(Value::string).into()),
                        ),
                    ]),
                ),
            ]),
            &["action"],
        ),
        web::web(browser),
        web::browser(),
        routine(
            "exec",
            concat!(
                "Run one executable with literal args, no shell. Bare names use PATH including shims. cwd relative to project (default); executable paths with directories relative to cwd. ",
                "env strings set and null removes variables after stripping inherited provider credentials. stdin sends text then EOF (default EOF). Non-TTY waits (default 10 seconds), timeout_seconds, previews and saved refs follow bash. For servers use wait_ms:0 then check readiness. ",
                "With tty:true omit stdin; always returns process_id for process write/resize/interrupt. stdout combines child streams, stderr carries bridge diagnostics.",
            ),
            Value::object([
                ("executable", string()),
                ("args", strings()),
                ("cwd", string()),
                (
                    "env",
                    Value::object([
                        ("type", Value::string("object")),
                        (
                            "additionalProperties",
                            Value::object([(
                                "type",
                                Value::Array(
                                    [Value::string("string"), Value::string("null")].into(),
                                ),
                            )]),
                        ),
                    ]),
                ),
                ("stdin", string()),
                ("tty", boolean()),
                ("cols", integer(1, Some(1000))),
                ("rows", integer(1, Some(1000))),
                ("wait_ms", integer(0, None)),
                ("timeout_seconds", integer(1, None)),
                ("output_limit_bytes", integer(1, None)),
                ("notify", notify()),
            ]),
            &["executable"],
        ),
    ]
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
