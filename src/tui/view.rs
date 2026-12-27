pub(in crate::tui) mod agents;
mod commands;
mod composer;
mod footer;
mod information;
mod menus;
pub(super) mod opening;
mod panel;
pub(super) mod processes;
mod quit;
mod references;
mod status;
pub(in crate::tui) mod todo;
#[cfg(test)]
use super::text;
use super::{line::Line, state::State};

pub struct Frame {
    #[cfg(test)]
    pub history: Vec<Vec<Line>>,
    pub live: Vec<Line>,
    pub cursor: Option<(usize, usize)>,
    pub composer: usize,
}

pub(super) struct Chrome {
    separate: bool,
    lines: Vec<Line>,
    cursor: Option<(usize, usize)>,
}

impl Chrome {
    pub fn capacity(&self, height: usize, reading: bool) -> usize {
        let available = height.saturating_sub(self.lines.len());
        available.saturating_sub(usize::from((reading || self.separate) && available >= 2))
    }
}

pub(super) fn chrome(state: &State, model: &str, directory: &str) -> Chrome {
    let (lines, cursor) = composer::render(
        state,
        model,
        directory,
        state.width.max(1),
        chrome_height(state).min(state.height),
    );
    // Only join the summary to a draft rule. A live status, a panel or a
    // queued draft (which may need the gap for a warning) keeps its space.
    let separate = !matches!(
        state.items.last(),
        Some(super::state::Item::TurnSummary { .. })
    ) || panel_open(state)
        || !state.queue.is_empty()
        || !lines.first().is_some_and(is_rule);
    opening::with_error(
        state,
        Chrome {
            separate,
            lines,
            cursor,
        },
    )
}

#[cfg(test)]
pub fn frame(state: &State, model: &str, directory: &str) -> Frame {
    let mut history = state.rows();
    let end = state.settled_len(0);
    let pending = history.split_off(end);
    let mut frame = lower(
        state,
        model,
        directory,
        history
            .iter()
            .flatten()
            .cloned()
            .chain(pending.into_iter().flatten())
            .collect(),
        state.height,
    );
    frame.history = history;
    frame
}

#[cfg(test)]
pub fn composer_frame(state: &State, model: &str, directory: &str) -> Frame {
    let (live, cursor) = composer::render(
        state,
        model,
        directory,
        state.width.max(1),
        chrome_height(state),
    );
    Frame {
        history: vec![],
        live,
        cursor,
        composer: 0,
    }
}

#[cfg(test)]
pub(super) fn lower(
    state: &State,
    model: &str,
    directory: &str,
    live: Vec<Line>,
    height: usize,
) -> Frame {
    let chrome = chrome(state, model, directory);
    lower_with_chrome(live, height, chrome)
}

pub(super) fn lower_with_chrome(mut live: Vec<Line>, height: usize, mut chrome: Chrome) -> Frame {
    let capacity = chrome.capacity(height, false);
    if live.len() > capacity {
        live.drain(..live.len() - capacity);
    }
    // Any reserved gap belongs to the dock, never to saved history.
    live.resize(height.saturating_sub(chrome.lines.len()), Line::default());
    let composer = live.len();
    let cursor = chrome.cursor.map(|(row, column)| (composer + row, column));
    live.append(&mut chrome.lines);
    Frame {
        #[cfg(test)]
        history: vec![],
        live,
        cursor,
        composer,
    }
}

/// Derived once from the active overlays: work may continue under a menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Interaction {
    Compose,
    Completion,
    Selector,
    Information,
    Todo,
    Agents,
    Processes,
    Quit,
}
impl State {
    pub(super) fn interaction(&self) -> Interaction {
        if self.quitting.is_some() {
            Interaction::Quit
        } else if self.processes.is_some() {
            Interaction::Processes
        } else if self.agents_panel.is_some() {
            Interaction::Agents
        } else if self.todo_panel.is_some() {
            Interaction::Todo
        } else if self.information.is_some() {
            Interaction::Information
        } else if self.selector.is_some() {
            Interaction::Selector
        } else if self.suggestions.panel {
            Interaction::Completion
        } else {
            Interaction::Compose
        }
    }

    pub(super) fn advance_write_hint(&mut self, frame: usize) -> bool {
        let shown = self.interaction() == Interaction::Compose
            && self.editor.text.is_empty()
            && self.activity.is_none()
            && self.width >= 2
            && self.height >= 2;
        let width = if shown {
            placeholder_width(self.width)
        } else {
            0
        };
        self.write_hint.advance(width, frame)
    }
}

fn placeholder_width(columns: usize) -> usize {
    if columns < 7 {
        columns
    } else {
        input_width(columns)
    }
}

pub(super) fn panel_open(state: &State) -> bool {
    state.interaction() != Interaction::Compose
}

pub(super) fn chrome_height(state: &State) -> usize {
    if state.height >= 12 && panel_open(state) {
        (state.height * 2 / 3).max(12).min(state.height)
    } else {
        state.height
    }
}

#[cfg(test)]
pub(super) fn capacity(state: &State, model: &str, directory: &str) -> usize {
    chrome(state, model, directory).capacity(state.height, false)
}

/// The draft's wrapping width in the composer.
pub(super) fn input_width(width: usize) -> usize {
    width.saturating_sub(1).max(1)
}

/// Log text width of the open process stream.
pub(super) fn process_width(state: &State) -> usize {
    processes::text_width(state.width.max(1))
}

/// Process list entries visible at once.
pub(super) fn process_capacity(state: &State) -> usize {
    composer::panel_room(state)
}

pub(super) fn agents_capacity(state: &State) -> usize {
    composer::panel_room(state)
}

pub(super) fn todo_dimensions(state: &State) -> (usize, usize) {
    composer::panel_dimensions(state)
}

/// Visible rows of the open process stream.
pub(super) fn process_log_rows(state: &State) -> usize {
    state.processes.as_ref().map_or(0, |panel| {
        processes::capacity(panel, state.width.max(1), composer::panel_room(state))
    })
}

fn is_rule(line: &Line) -> bool {
    line.spans
        .first()
        .is_some_and(|s| s.style == super::theme::HAIRLINE && s.text.starts_with('─'))
}

/// Keep scroll position on the lower rule, never in the transcript. A
/// warning on that rule gets the available gap instead of disappearing.
pub(super) fn reading(frame: &mut Frame, state: &State, below: usize, fresh: bool) {
    if panel_open(state) {
        return;
    }
    let Some((caret, _)) = frame.cursor else {
        return;
    };
    let Some(index) = (caret + 1..frame.live.len())
        .rev()
        .find(|&i| is_rule(&frame.live[i]))
    else {
        return;
    };
    let columns = state.width;
    let line = Line::new(
        &format!("{below} below{}", if fresh { " · new" } else { "" }),
        super::theme::MUTED,
    );
    let mut key = panel::keycap("Alt+End");
    if columns >= 60 {
        key.push(" latest", super::theme::DIM);
    }
    if !state.queue.is_empty()
        && frame.composer >= 2
        && let Some(n) = status::notice(state, columns)
        && status::priority(state).is_some_and(|n| {
            matches!(
                n.kind,
                super::state::Kind::Error | super::state::Kind::Warning
            )
        })
    {
        frame.live[frame.composer - 1] = n;
    }
    frame.live[index] = composer::rule(columns, super::theme::HAIRLINE, &[line], &key);
}

pub(super) fn scroll_information(state: &mut State, code: u16) {
    let room = composer::panel_room(state);
    if let Some(info) = &mut state.information {
        information::scroll(info, code, state.width.max(1), room);
    }
}

pub(super) fn scroll_information_by(state: &mut State, delta: i16) {
    let room = composer::panel_room(state);
    if let Some(info) = &mut state.information {
        information::scroll_by(info, delta, state.width.max(1), room);
    }
}

/// Whether `line` is a panel's focused row.
#[cfg(test)]
pub(super) fn focused(line: &Line) -> bool {
    line.spans
        .iter()
        .any(|span| span.background == Some(super::theme::SELECTED_SURFACE))
}

#[cfg(test)]
mod composer_tests;
#[cfg(test)]
mod delete_tests;
#[cfg(test)]
mod footer_tests;
#[cfg(test)]
mod information_tests;
#[cfg(test)]
mod navigation_tests;
#[cfg(test)]
mod panel_tests;
#[cfg(test)]
mod resize_tests;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod tests;
