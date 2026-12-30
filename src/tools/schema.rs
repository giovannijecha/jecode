use crate::{json::Value, mode::Mode};
mod inspect;
pub(crate) const INSPECT: &str = "jecode_inspect";
use std::sync::OnceLock;
pub(super) mod actions;
mod collaboration;
mod web;

pub(crate) const NO_BROWSER: &str = "jecode_no_browser";

#[derive(Clone, Copy, PartialEq)]
enum Audience {
    Child,
    Main,
}

/// The Full catalog for a main agent or a collaborator with browser access.
#[cfg(test)]
pub fn definitions_for(delegation: bool) -> &'static Value {
    let audience = if delegation {
        Audience::Main
    } else {
        Audience::Child
    };
    &catalog(audience, true, Mode::Full).0
}

pub(crate) fn advertised_definitions(delegation: bool, system: Option<&Value>) -> &'static Value {
    &advertised(delegation, system).0
}

pub fn encoded_size_for(delegation: bool, system: Option<&Value>) -> usize {
    advertised(delegation, system).1
}

fn advertised(delegation: bool, system: Option<&Value>) -> &'static (Value, usize) {
    // Browser availability is pinned at creation.
    let browser = system.and_then(|value| value.get(NO_BROWSER)) != Some(&Value::Bool(true));
    let mode = if system.and_then(|s| s.get(INSPECT)) == Some(&Value::Bool(true)) {
        Mode::Inspect
    } else {
        Mode::Full
    };
    let audience = if delegation {
        Audience::Main
    } else {
        Audience::Child
    };
    catalog(audience, browser, mode)
}

fn catalog(audience: Audience, browser: bool, mode: Mode) -> &'static (Value, usize) {
    type Slots = [OnceLock<(Value, usize)>; 2];
    static FULL: Slots = [const { OnceLock::new() }; 2];
    static WITHOUT_BROWSER: Slots = [const { OnceLock::new() }; 2];
    static ANALYSIS: Slots = [const { OnceLock::new() }; 2];
    let slots = match (mode, browser) {
        (Mode::Inspect, _) => &ANALYSIS,
        (Mode::Full, true) => &FULL,
        (Mode::Full, false) => &WITHOUT_BROWSER,
    };
    slots[audience as usize].get_or_init(|| {
        let value = build_definitions(audience, browser && mode == Mode::Full, mode);
        let size = value.encode().len();
        (value, size)
    })
}

pub(super) fn definitions() -> &'static Value {
    &catalog(Audience::Main, true, Mode::Full).0
}

pub(super) fn parameters(name: &str) -> Option<&'static Value> {
    definitions()
        .as_array()?
        .iter()
        .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))?
        .get("parameters")
}

#[cfg(test)]
fn encoded_size() -> usize {
    catalog(Audience::Main, true, Mode::Full).1
}

pub(super) fn string() -> Value {
    Value::object([("type", Value::string("string"))])
}

pub(super) fn integer(min: usize, max: Option<usize>) -> Value {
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

pub(super) fn choices(items: &[&str]) -> Value {
    Value::object([
        ("type", Value::string("string")),
        (
            "enum",
            Value::Array(items.iter().copied().map(Value::string).collect()),
        ),
    ])
}

pub(super) fn boolean() -> Value {
    Value::object([("type", Value::string("boolean"))])
}

pub(super) fn strings() -> Value {
    Value::object([("type", Value::string("array")), ("items", string())])
}

pub(super) fn object(properties: Value, required: &[&str]) -> Value {
    Value::object([
        ("type", Value::string("object")),
        ("properties", properties),
        (
            "required",
            Value::Array(required.iter().map(|name| Value::string(*name)).collect()),
        ),
        ("additionalProperties", Value::Bool(false)),
    ])
}

/// An edit's ordered replacements.
fn replacements() -> Value {
    Value::object([
        ("type", Value::string("array")),
        ("minItems", Value::number(1)),
        (
            "items",
            object(
                Value::object([("old_text", string()), ("new_text", string())]),
                &["old_text", "new_text"],
            ),
        ),
    ])
}

fn build_definitions(audience: Audience, browser: bool, mode: Mode) -> Value {
    let mut tools = base_definitions(browser);
    if !browser {
        tools.retain(|tool| tool.get("name").and_then(Value::as_str) != Some("browser"));
    }
    tools.extend(super::discovery::definitions());
    if audience != Audience::Child {
        tools.push(collaboration::definition());
    }
    if mode == Mode::Inspect {
        inspect::limit(&mut tools);
    }
    Value::Array(tools)
}

pub(super) fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    Value::object([
        ("name", Value::string(name)),
        ("description", Value::string(description)),
        ("parameters", object(properties, required)),
    ])
}

fn base_definitions(browser: bool) -> Vec<Value> {
    vec![
        tool(
            "read",
            concat!(
                "Read one UTF-8 file or reference by path. ",
                "Text: 1-based offset (default 1), limit 200 (max 2000), 64 KiB/page. Follow next_offset; when partial_line:true also pass next_byte_offset as byte_offset (0-based within line offset). total_lines at EOF. ",
                "Images/PDFs are detected by content, shown next request and saved as attachment:ID independent of source. Paging does not crop. ",
                "Refs: tmp:relative/path; skill:name[/file] (default SKILL.md); attachment:ID (text, media or path); output:SESSION:ID:stdout or :stderr. ",
                "history:INDEX (zero-based original message), history:requests (ordered user requests and index of long tool results >= 200 lines), history:memory (summary), history:processes (outcomes). Withdrawn input excluded. History, skills, attachments and output survive compaction/resume. If context_truncated, read history_reference in small pages.",
            ),
            Value::object([
                ("path", string()),
                ("offset", integer(1, None)),
                ("limit", integer(1, None)),
                ("byte_offset", integer(0, None)),
            ]),
            &["path"],
        ),
        tool(
            "write",
            "Create or replace one complete UTF-8 text file and missing parent directories. Use project paths for deliverables and tmp:relative/path for disposable work. Supply the entire content, including intended line endings; an empty string empties the file. Returns status (created, replaced or unchanged) and bytes.",
            Value::object([("path", string()), ("content", string())]),
            &["path", "content"],
        ),
        tool(
            "edit",
            concat!(
                "Apply ordered, exact replacements in one existing UTF-8 project or tmp: file. Prefer edit for focused changes. ",
                "Each nonempty old_text must match exactly once after earlier edits, including whitespace and line endings. Empty new_text deletes. ",
                "Atomic: if any edit fails, nothing is saved. Returns status (edited or unchanged) and applied count.",
            ),
            Value::object([("path", string()), ("edits", replacements())]),
            &["path", "edits"],
        ),
        tool(
            "execute",
            concat!(
                "Run a native program as the user. No sandbox or shell parsing; stdin closed. Pass literal args. Bare names use PATH; relative executables resolve from cwd. ",
                "cwd is workspace-relative (default '.'), tmp: or absolute. Standalone tmp:relative/path words in executable, args or cwd resolve to session scratch; JECODE_TMP/TMPDIR/TEMP/TMP point there too. ",
                "Child-only string env overrides are omitted from history; never pass secrets. ",
                "wait_ms defaults to 10000; 0 returns immediately without stopping work. A wait expiring never kills the process; check status and root_exit_code independently (running may include descendants). ",
                "stdout and stderr contain bounded 8 KiB previews and output: references for read/search. Use process to list, poll or stop.",
            ),
            Value::object([
                ("executable", string()),
                ("args", strings()),
                ("cwd", string()),
                (
                    "env",
                    Value::object([
                        ("type", Value::string("object")),
                        ("additionalProperties", string()),
                    ]),
                ),
                ("wait_ms", integer(0, None)),
            ]),
            &["executable"],
        ),
        tool(
            "process",
            concat!(
                "Manage this conversation's supervised programs. ",
                "list takes no other fields and reports active and recent jobs with status, root_exit_code and output references. ",
                "poll requires process_id, waits up to wait_ms (default 0) for completion or root exit, and returns only new output (bounded 8 KiB per stream). ",
                "stop requires process_id, terminates the supervised tree and returns its observation. ",
                "Use read/search on output: references for omitted bytes. Handles end when the conversation switches or Jecode exits.",
            ),
            Value::object([
                ("action", choices(&["list", "poll", "stop"])),
                ("process_id", string()),
                ("wait_ms", integer(0, None)),
            ]),
            &["action"],
        ),
        web::web(browser),
        web::browser(),
    ]
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
