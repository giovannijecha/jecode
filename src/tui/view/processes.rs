//! A filtered list and the selected command's retained output. The panel
//! follows its own stream positions, independent of the model's cursors.
use super::panel::{self, Field, Part, Sheet, key};
use crate::tools::processes::Process;
use crate::tui::{
    activity,
    line::Line,
    processes::{Logs, Panel, STREAMS},
    text,
    theme::{BAD, BODY, MUTED, SELECTED_SURFACE, STRONG, WARNING},
};

pub(super) fn sheet(panel: &Panel, columns: usize) -> Sheet<'_> {
    let total = panel.processes.len();
    let running = panel.processes.iter().filter(|p| p.active()).count();
    let (value, caret) = panel
        .filter
        .viewport(columns.saturating_sub(1).max(1), false);
    let mut keys = vec![];
    if let Some(logs) = &panel.logs {
        keys.push(key("↑↓", "scroll").optional());
        keys.push(key(
            "Tab",
            if logs.stream == 0 { "errors" } else { "output" },
        ));
    } else if panel.selected_process().is_some() {
        keys.push(key("↑↓", "move").optional());
        keys.push(key("Enter", "output"));
    }
    if panel
        .selected_process()
        .is_some_and(|p| p.status == "running")
    {
        keys.push(key("Ctrl+D", "stop"));
    }
    keys.push(key(
        "Esc",
        if panel.logs.is_some() {
            "back"
        } else {
            "close"
        },
    ));
    Sheet {
        title: panel::title(None, "Processes", ""),
        aside: if total == 0 {
            Line::default()
        } else {
            Line::new(
                &format!("{running} running · {} recent", total - running),
                MUTED,
            )
        },
        field: Some(Field {
            label: String::new(),
            value,
            caret,
            placeholder: "Find a process",
            suffix: "",
        }),
        draft_caret: false,
        head: vec![],
        total: None,
        body: Box::new(move |room| body(panel, columns, room)),
        tail: Box::new(move |overflow| {
            if let Some(target) = &panel.confirm_stop {
                panel::keys(
                    &[
                        key(
                            "Enter",
                            if target.status == "running" {
                                "stop"
                            } else {
                                "back"
                            },
                        ),
                        key("Esc", "cancel"),
                    ],
                    columns,
                    false,
                )
            } else {
                panel::keys(&keys, columns, overflow)
            }
        }),
        confirming: panel.confirm_stop.is_some(),
    }
}

pub(in crate::tui) fn text_width(columns: usize) -> usize {
    columns.saturating_sub(3).max(1)
}

fn command(process: &Process, on: bool, columns: usize) -> Line {
    let name = Line::new(
        &single_line(&process.command),
        if on { STRONG.bold() } else { STRONG },
    );
    let mut facts = String::new();
    if columns >= 80 {
        facts.push_str(&format!("{} · ", process.id));
    }
    facts.push_str(&display_status(process));
    if columns >= 32 {
        facts.push_str(&format!(" · {}", activity::duration(process.elapsed())));
    }
    panel::spread(
        name,
        Line::new(&facts, MUTED),
        columns.saturating_sub(1),
        None,
    )
}

fn body(panel: &Panel, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let filtered = panel.filtered();
    let total = filtered.len();
    let mut details = vec![];
    let mut stream_rows = vec![];
    if let Some(target) = &panel.confirm_stop {
        let prompt = if target.status == "running" {
            format!("Stop {} · {}?", target.id, single_line(&target.command))
        } else {
            format!("{} · {}", target.id, target.label())
        };
        details.push((Line::new(&prompt, WARNING).shortened(columns), Part::Focus));
    } else if let Some(logs) = &panel.logs {
        let mode = if logs.views[logs.stream].follow {
            ""
        } else {
            " · paused"
        };
        let stream = format!("{}{mode}", STREAMS[logs.stream]);
        let id_width = panel::text_width(columns).saturating_sub(text::cells(&stream) + 3);
        let title = if id_width >= 4 {
            format!("{} · {stream}", text::ellipsize_start(&logs.id, id_width))
        } else {
            stream
        };
        details.push((panel::indent(Line::new(&title, MUTED), columns), Part::Keep));
        stream_rows = log(panel, logs, columns, room.saturating_sub(2).max(1));
    }
    let limit = room
        .saturating_sub(details.len() + stream_rows.len())
        .max(1);
    let start = panel::start(panel.selected, total, limit);
    let mut out = if let Some(process) = panel
        .confirm_stop
        .as_ref()
        .or_else(|| panel.logs.as_ref()?.process.as_ref())
        && filtered
            .get(panel.selected)
            .is_none_or(|p| p.id != process.id)
    {
        // A live state change may remove the selected item from the filter.
        vec![(
            panel::surfaced(
                panel::fit(command(process, true, columns), columns, None),
                SELECTED_SURFACE,
            ),
            Part::Keep,
        )]
    } else if panel
        .logs
        .as_ref()
        .is_some_and(|logs| logs.process.is_none())
    {
        vec![(Line::new("Process unavailable", MUTED), Part::Keep)]
    } else if total == 0 {
        vec![(
            Line::new(
                if panel.processes.is_empty() {
                    "No processes"
                } else {
                    "No matches"
                },
                MUTED,
            ),
            Part::Keep,
        )]
    } else {
        let shown = filtered
            .iter()
            .enumerate()
            .skip(start)
            .take(limit)
            .map(|(index, process)| {
                let on = index == panel.selected;
                (
                    command(process, on, columns),
                    on.then_some(SELECTED_SURFACE),
                )
            })
            .collect();
        panel::window(shown, start, total, limit, columns)
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                let distance = (index + start).abs_diff(panel.selected);
                (
                    line,
                    if distance == 0 {
                        Part::Keep
                    } else {
                        Part::Row(distance)
                    },
                )
            })
            .collect()
    };
    out.append(&mut details);
    out.append(&mut stream_rows);
    out
}

/// The log rows of `text` wrapped at spaces to `width` cells.
pub(in crate::tui) fn rows(text: &str, width: usize) -> Vec<Line> {
    let text = text::clean(text);
    if text.is_empty() {
        return vec![];
    }
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if width == 1 {
        let mut rows = Vec::new();
        let mut character = 0;
        let mut empty = true;
        for glyph in text::glyphs(text) {
            if glyph.text == "\n" {
                if empty {
                    let mut line = Line::default().at_source(0);
                    line.origin.as_mut().unwrap().character = character;
                    rows.push(line);
                }
                empty = true;
            } else {
                let mut line =
                    Line::new(if glyph.cells > 1 { "…" } else { glyph.text }, BODY).at_source(0);
                line.origin.as_mut().unwrap().character = character;
                rows.push(line);
                empty = false;
            }
            character += glyph.text.chars().count();
        }
        if empty {
            let mut line = Line::default().at_source(0);
            line.origin.as_mut().unwrap().character = character;
            rows.push(line);
        }
        rows
    } else {
        Line::new(text, BODY).at_source(0).wrap(width, true)
    }
}

pub(in crate::tui) fn row_starts(text: &str, width: usize) -> Vec<usize> {
    rows(text, width)
        .into_iter()
        .map(|line| line.origin.unwrap().character)
        .collect()
}

pub(in crate::tui) fn row_at(starts: &[usize], anchor: usize) -> usize {
    starts
        .partition_point(|&start| start <= anchor)
        .saturating_sub(1)
}

/// The rows above the stream: failures, or why there is no output.
fn notes(panel: &Panel, logs: &Logs, columns: usize) -> Vec<Line> {
    let process = panel.selected_process();
    let view = &logs.views[logs.stream];
    let errors = [
        process.and_then(|process| process.error.as_deref()),
        view.error.as_deref(),
    ];
    let mut notes: Vec<Line> = errors
        .into_iter()
        .flatten()
        .map(|error| panel::indent(Line::new(&single_line(error), BAD), columns))
        .collect();
    if let Some(process) = process
        && let Some(root) = &process.root
        && process.status != "exited"
    {
        let (label, tone) = if process.active() {
            // The header already names the live state. Keep room for what remains.
            (Process::root_detail(root), MUTED)
        } else {
            match root.exit_code {
                Some(code) => (format!("Root had exited {code}"), MUTED),
                None => ("Root had exited without a code".into(), WARNING),
            }
        };
        notes.push(panel::indent(Line::new(&label, tone), columns));
        if process.active()
            && let Some(remaining) = &root.remaining
        {
            for (pid, image) in remaining.processes.iter().take(4) {
                notes.push(panel::indent(
                    Line::new(&format!("{pid} · {}", single_line(image)), MUTED),
                    columns,
                ));
            }
        }
    }
    let empty = rows(&stream(logs), text_width(columns)).is_empty();
    if empty && view.error.is_none() {
        let finished = process.is_none_or(|process| !process.active());
        let empty = if logs.stream == 1 {
            "No errors"
        } else if finished {
            "No output"
        } else {
            "No output yet"
        };
        notes.push(panel::indent(Line::new(empty, MUTED), columns));
    }
    notes
}

fn stream(logs: &Logs) -> String {
    logs.views[logs.stream].display_text(logs.interactive && logs.stream == 0)
}

/// Total rows of the open stream and the rows visible at once in a panel
/// body of `room` rows.
pub(in crate::tui) fn metrics(panel: &Panel, columns: usize, room: usize) -> (usize, usize) {
    let Some(logs) = &panel.logs else {
        return (0, room);
    };
    let notes = notes(panel, logs, columns).len();
    (
        rows(&stream(logs), text_width(columns)).len(),
        room.saturating_sub(notes + 2).max(1),
    )
}

/// The notes, then the stream's window: the newest rows while following,
/// else from the row holding the reading anchor.
fn log(panel: &Panel, logs: &Logs, columns: usize, room: usize) -> Vec<(Line, Part)> {
    let view = &logs.views[logs.stream];
    let mut out: Vec<(Line, Part)> = notes(panel, logs, columns)
        .into_iter()
        .map(|line| (line, Part::Keep))
        .collect();
    let limit = room.saturating_sub(out.len()).max(1);
    let all = rows(&stream(logs), text_width(columns));
    let total = all.len();
    let bottom = total.saturating_sub(limit);
    let offset = if view.follow {
        bottom
    } else {
        all.iter()
            .rposition(|line| {
                line.origin
                    .is_some_and(|origin| origin.character <= view.anchor)
            })
            .unwrap_or(0)
            .min(bottom)
    };
    let overflow = total > limit && columns >= 7;
    let inset = columns.saturating_sub(2 + usize::from(overflow)).max(1);
    for (index, line) in all.into_iter().enumerate().skip(offset).take(limit) {
        let mut row = panel::fit(line, inset, None).indent("  ", MUTED);
        if overflow {
            let (glyph, style) = panel::scrollbar(index - offset, offset, total, limit);
            row.push(glyph, style);
        }
        // The newest rows stay longest while following.
        let distance = if view.follow {
            offset + limit - 1 - index
        } else {
            index - offset
        };
        out.push((
            row,
            if distance == 0 {
                Part::Focus
            } else {
                Part::Row(distance)
            },
        ));
    }
    out
}

/// The state column's short word; the output view explains a root exit.
fn display_status(process: &Process) -> String {
    match (process.status, &process.root) {
        ("running", Some(root)) => root.exit_code.map_or_else(
            || "root exited".into(),
            |code| format!("root exited {code}"),
        ),
        ("stopping", _) => "stopping".into(),
        _ => process.label(),
    }
}

fn single_line(value: &str) -> String {
    text::clean(value).replace('\n', " ")
}

#[cfg(test)]
mod tests;
