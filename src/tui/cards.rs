use super::{
    line::Line,
    text,
    theme::{DIM, STRONG, Style},
};
use crate::{file_change::Change, json::Value};

mod agents;
mod badge;
mod chapter;
mod content;
mod diff;
mod discovery;
mod edit_fallback;
mod edits;
mod failure;
#[cfg(test)]
mod ink_tests;
mod lsp;
mod mcp;
mod outcome;
mod presentation;
mod rhythm;
mod root;
#[cfg(test)]
mod root_tests;
mod streams;
mod summary;
mod title;
mod work;
pub(in crate::tui) use badge::level;
pub use chapter::{
    groupable as chapter_groupable, header as chapter_header, label as chapter_label,
};
pub use presentation::Presentation;

#[derive(Clone, Copy)]
pub struct Tool<'a> {
    pub name: &'a str,
    pub arguments: &'a Value,
    pub summary: &'a str,
    pub result: Option<&'a Value>,
    pub change: Option<&'a Change>,
    pub presentation: &'a Presentation,
}

/// A card's rows, and whether Ctrl+O would show more of it.
pub struct Card {
    pub rows: Vec<Line>,
    pub hidden: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Running,
    Background,
    Stopped,
    Failed,
    /// A collaborator's outcome is not confirmed, such as after a restart.
    Unknown,
    Done,
}

impl Status {
    fn of(tool: &Tool<'_>) -> Self {
        let Some(result) = tool.result else {
            return Self::Running;
        };
        if tool.name == "collaboration" {
            return agents::status(result);
        }
        if crate::events::not_run(result).is_some() {
            return Self::Stopped;
        }
        if tool.name == "mcp" {
            match result.get("outcome").and_then(Value::as_str) {
                Some("unknown") => return Self::Unknown,
                Some("not_executed") => return Self::Stopped,
                _ => {}
            }
        }
        if tool.name == "lsp" {
            match result.get("status").and_then(Value::as_str) {
                Some("cancelled" | "timed_out" | "stopped" | "settings_changed") => {
                    return Self::Stopped;
                }
                Some(
                    "crashed"
                    | "restart_suppressed"
                    | "not_found"
                    | "failed"
                    | "configuration_error"
                    | "invalid_input"
                    | "server_error"
                    | "protocol_error",
                ) => {
                    return Self::Failed;
                }
                _ => {}
            }
        }
        let process = crate::events::process_status(result);
        if matches!(process, Some("running" | "stopping")) {
            Self::Background
        } else if flag(result, "cancelled")
            || flag(result, "timed_out")
            || matches!(process, Some("stopped" | "timed_out"))
        {
            Self::Stopped
        } else if result
            .get("error")
            .is_some_and(|error| error != &Value::Null)
            || matches!(tool.name, "bash" | "exec" | "process")
                && result
                    .get("exit_code")
                    .is_some_and(|code| code != &Value::number(0) && code != &Value::Null)
            // A process that exited with no code was killed by a signal.
            || process == Some("exited") && result.get("exit_code") == Some(&Value::Null)
            || tool.name == "exec"
                && result.get("launch").and_then(Value::as_str) == Some("persistent")
                && result.get("application").and_then(Value::as_str) == Some("exited")
                && result.get("exit_code") == Some(&Value::Null)
        {
            Self::Failed
        } else {
            Self::Done
        }
    }
}

pub(super) struct Body {
    rows: Vec<Line>,
    hidden: usize,
    hidden_hunks: usize,
    unit: &'static str,
}

impl Body {
    fn new(rows: Vec<Line>) -> Self {
        Self {
            rows,
            hidden: 0,
            hidden_hunks: 0,
            unit: "lines",
        }
    }

    /// What Ctrl+O would add: `+6 lines`, or `+1 hunk · 6 rows`.
    fn more(&self) -> String {
        if self.hidden_hunks > 0 {
            let hunks = if self.hidden_hunks == 1 {
                "hunk"
            } else {
                "hunks"
            };
            return format!("+{} {hunks} · {} rows", self.hidden_hunks, self.hidden);
        }
        let unit = if self.hidden == 1 {
            self.unit.strip_suffix('s').unwrap_or(self.unit)
        } else {
            self.unit
        };
        format!("+{} {unit}", self.hidden)
    }
}

#[cfg(test)]
pub fn render(tool: Tool<'_>, columns: usize) -> Vec<Line> {
    card(tool, columns, false).rows
}

/// A fixed-width badge and separate collaborator identity: shimmering while
/// it works, red after a failure, amber when stopped, lit on the quiet
/// surface when unknown.
pub(in crate::tui) fn agent_badge(name: &str, state: &str) -> Line {
    badge::agent(
        name,
        match state {
            "running" | "stopping" => Status::Running,
            "failed" => Status::Failed,
            "stopped" => Status::Stopped,
            "unknown" => Status::Background,
            _ => Status::Done,
        },
    )
}

/// One card. `keycap` names Ctrl+O on the row that counts hidden lines.
pub fn card(tool: Tool<'_>, columns: usize, keycap: bool) -> Card {
    let mut card = if tool.name == "ask_user" {
        work::ask(tool, columns)
    } else if tool.name == "todo_list" {
        work::todo(tool, columns)
    } else if tool.name == "collaboration" {
        agents::card(tool, columns, keycap)
    } else if tool.name == "mcp" {
        mcp::card(tool, columns, keycap)
    } else if tool.name == "lsp" {
        lsp::card(tool, columns, keycap)
    } else if tool.name == "edit" && crate::tools::edit::several(tool.arguments) {
        edits::card(tool, columns, keycap)
    } else if matches!(tool.name, "read" | "write" | "edit") {
        file_card(tool, columns, keycap)
    } else {
        rhythm::card(tool, columns, keycap)
    };
    if keycap
        && !tool.presentation.expanded
        && card.hidden
        && matches!(tool.name, "ask_user" | "todo_list")
        && !card.rows.is_empty()
    {
        let title = card.rows.remove(0);
        card.rows.splice(0..0, hint(title, "expand", columns));
    }
    // The turn-level key belongs to its first card. Keep a wrapped title
    // together when the first row has no room for the key.
    if keycap && tool.presentation.expanded && !card.rows.is_empty() {
        let titled = card
            .rows
            .iter()
            .take_while(|row| row.origin.is_some_and(|origin| origin.line == 0))
            .count()
            .max(1);
        let first = hint(card.rows.remove(0), "collapse", columns);
        if first.len() == 1 || titled == 1 {
            card.rows.splice(0..0, first);
        } else {
            card.rows.insert(0, first.into_iter().next().unwrap());
            let last = hint(card.rows.remove(titled - 1), "collapse", columns);
            card.rows.splice(titled - 1..titled - 1, last);
        }
    }
    card
}

fn file_card(tool: Tool<'_>, columns: usize, keycap: bool) -> Card {
    let status = Status::of(&tool);
    let expanded = tool.presentation.expanded;
    // Diff limits leave only the supplied replacements; file coordinates
    // cannot be recovered from those snippets.
    let snippet_change = (tool.change.is_none() && tool.name == "edit" && status == Status::Done)
        .then(|| edit_fallback::single_change(tool.arguments))
        .flatten();
    let change = tool
        .change
        .or(snippet_change.as_ref())
        .filter(|_| status == Status::Done);
    let (name, target) = heading(&tool);
    let mut rows = title::rows(name, &target, status, columns, expanded);
    let titled = rows.len();
    let summary = summary::line(&tool, status, change);
    let fact = if tool.name == "read" && !expanded {
        summary::compact_read(summary, columns.saturating_sub(4))
    } else {
        preview(summary, columns.saturating_sub(4), expanded)
    };
    // The facts join a one-row title when they fit; otherwise they hang.
    match rows.as_mut_slice() {
        [title] if text::cells(&title.plain()) + 2 + text::cells(&fact.plain()) <= columns => {
            title.push("  ", DIM);
            title.spans.extend(fact.spans);
        }
        _ => rows.extend(line_rows(&fact, columns, 1, "  ⎿ ", "    ", DIM)),
    }
    let facts = rows.len();
    let mut hidden = false;
    let mut diff = false;
    if let Some(result) = tool.result {
        let mut body = if (result.get("error").is_some()
            && !(tool.name == "read" && result.get("files").is_some()))
            || (tool.name == "edit" && status != Status::Done)
        {
            Body::new(Vec::new())
        } else if let Some(change) = change.filter(|change| change.created) {
            content::created(change, field(tool.arguments, "path"), columns, expanded)
        } else if let Some(change) = change {
            diff = true;
            diff::render(change, field(tool.arguments, "path"), columns, expanded)
        } else {
            content::render(&tool, result, status, columns, expanded)
        };
        if body.hidden > 0 {
            hidden = true;
            let origin = body
                .rows
                .iter()
                .filter_map(|line| line.origin)
                .map(|origin| origin.line)
                .max()
                .unwrap_or(2)
                + 1;
            // A diff runs from column 2, so its count does too.
            let gutter = if diff { "  " } else { "    " };
            let mut more = line_rows(
                &Line::new(&body.more(), DIM),
                columns,
                origin,
                gutter,
                gutter,
                DIM,
            );
            if keycap && let Some(last) = more.pop() {
                more.extend(hint(last, "expand", columns));
            }
            body.rows.extend(more);
        }
        rows.extend(body.rows);
        rows.extend(content::notices(tool.name, result, columns, expanded));
    }
    // A single Read deliberately hides its source without counting hidden rows.
    // The compact fact still needs the turn-level key when source was captured.
    if tool.name == "read"
        && !expanded
        && tool
            .result
            .is_some_and(|result| result.get("content").is_some() || result.get("files").is_some())
    {
        hidden = true;
        if keycap && let Some(last) = rows.pop() {
            rows.extend(hint(last, "expand", columns));
        }
    }
    // A diff runs from column 2 below its facts, outside the tree.
    let hung = if diff { facts } else { rows.len() };
    badge::hang(&mut rows[titled..hung], true);
    Card { rows, hidden }
}

fn heading<'a>(tool: &Tool<'a>) -> (&'a str, String) {
    let skill = (tool.name == "read")
        .then(|| skill_name(field(tool.arguments, "path")))
        .flatten();
    let name = match tool.name {
        "read" if skill.is_some() => "Skills",
        "write"
            if Status::of(tool) == Status::Done
                && tool.change.is_some_and(|change| !change.created) =>
        {
            "Update"
        }
        "collaboration" => field(tool.arguments, "label"),
        other => title_name(other),
    };
    let target = match tool.name {
        "bash" => field(tool.arguments, "command").into(),
        "list" | "search" | "exec" | "process" | "web" | "browser" | "agent" | "mcp" | "lsp"
        | "steps" => crate::events::target(tool.name, tool.arguments),
        "read" if tool.arguments.get("paths").is_some() => summary::paths(tool.arguments),
        _ => skill.unwrap_or(field(tool.arguments, "path")).into(),
    };
    (name, target)
}

fn title_name(tool: &str) -> &str {
    match tool {
        "goal" => "Goal",
        "read" => "Read",
        "list" => "List",
        "search" => "Search",
        "write" => "Save",
        "edit" => "Update",
        "bash" => "Bash",
        "exec" => "Exec",
        "process" => "Proc",
        "web" => "HTTP",
        "browser" => "Browse",
        "agent" => "Agents",
        "mcp" => "MCP call",
        "lsp" => "LSP call",
        "steps" => "Sequence",
        other => other,
    }
}

/// `UPDATE` in its family colour, as a Work chapter names a tool.
pub(in crate::tui) fn tool_title(tool: &str) -> Line {
    let name = title_name(tool);
    Line::new(&name.to_uppercase(), badge::ink(name).bold())
}

/// `row` with Ctrl+O ending two cells from the edge, or the key on its own row.
fn hint(row: Line, label: &str, columns: usize) -> Vec<Line> {
    let mut cap = Line::new("Ctrl+O", STRONG.bold());
    cap.push(&format!(" {label}"), DIM);
    let used = text::cells(&row.plain());
    let room = text::cells(&cap.plain());
    if used + 4 + room <= columns {
        let mut row = row;
        row.push(&" ".repeat(columns - 2 - used - room), DIM);
        vec![row.append(cap)]
    } else {
        // No room beside the title: the key takes its own row, still ending
        // two cells from the edge like every other key.
        let origin = row.origin;
        let mut own = Line::new(&" ".repeat(columns.saturating_sub(2 + room)), DIM);
        own = own.append(cap).shortened(columns);
        own.origin = origin;
        vec![row, own]
    }
}

fn skill_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix("skill:")?;
    let name = name.strip_suffix("/SKILL.md").unwrap_or(name);
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "line" } else { "lines" }
}

fn preview(line: Line, width: usize, expanded: bool) -> Line {
    if expanded {
        line
    } else {
        // A wide glyph can leave one unused cell at each wrap boundary.
        line.shortened(width.saturating_sub(1).max(1).saturating_mul(3))
    }
}

/// `line` word-wrapped under `first`, then `rest`, in the `gutter` style.
fn line_rows(
    line: &Line,
    columns: usize,
    source: usize,
    first: &str,
    rest: &str,
    gutter: Style,
) -> Vec<Line> {
    line.clone()
        .at_source(source)
        .wrap(columns.saturating_sub(text::cells(first)).max(1), true)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            row.gutter(if index == 0 { first } else { rest }, gutter)
                .shortened(columns)
        })
        .collect()
}

fn wrapped(
    value: &str,
    style: Style,
    columns: usize,
    source: usize,
    first: &str,
    rest: &str,
    words: bool,
) -> Vec<Line> {
    Line::new(value, style)
        .at_source(source)
        .wrap(columns.saturating_sub(text::cells(first)).max(1), words)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            row.gutter(if index == 0 { first } else { rest }, DIM)
                .shortened(columns)
        })
        .collect()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key) == Some(&Value::Bool(true))
}
fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
mod chapter_tests;
#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod edit_fallback_tests;
#[cfg(test)]
pub(super) mod failure_tests;
#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod rhythm_tests;
#[cfg(test)]
mod skill_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod typed_tests;
