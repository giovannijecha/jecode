pub(in crate::tui) mod agents;
mod ask;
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
    pub header: Vec<Line>,
    #[cfg(test)]
    pub history: Vec<Vec<Line>>,
    pub live: Vec<Line>,
    pub cursor: Option<(usize, usize)>,
    pub composer: usize,
}

pub(super) struct Chrome {
    lines: Vec<Line>,
    cursor: Option<(usize, usize)>,
}

impl Chrome {
    pub fn capacity(&self, height: usize) -> usize {
        let available = height.saturating_sub(self.lines.len());
        available.saturating_sub(usize::from(available >= 2))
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
    opening::with_error(state, Chrome { lines, cursor })
}

#[cfg(test)]
pub fn frame(state: &State, model: &str, directory: &str) -> Frame {
    let mut history = state.rows();
    let end = state.settled_len();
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
        header: vec![],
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
    let available = height.saturating_sub(chrome.lines.len());
    // Keep room for a content row as well as the gap. The gap belongs to the
    // temporary input area, so it never becomes saved history on its own.
    let separated = available >= 2;
    let capacity = available.saturating_sub(usize::from(separated));
    if live.len() > capacity {
        live.drain(..live.len() - capacity);
    }
    live.resize(capacity, Line::default());
    if separated {
        live.push(Line::default());
    }
    let composer = live.len();
    let cursor = chrome.cursor.map(|(row, column)| (composer + row, column));
    live.append(&mut chrome.lines);
    Frame {
        #[cfg(test)]
        header: vec![],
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
    Question,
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
        } else if self.ask_panel.is_some() && self.question.is_some() {
            Interaction::Question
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
    chrome(state, model, directory).capacity(state.height)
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

/// The Ask block's body window while a question holds the composer.
pub(super) fn ask_window(state: &State) -> Option<ask::Window> {
    ask::window(state)
}

pub(super) fn todo_dimensions(state: &State) -> (usize, usize) {
    composer::panel_dimensions(state)
}

/// Total and visible rows of the open process stream.
pub(super) fn process_log_rows(state: &State) -> (usize, usize) {
    state.processes.as_ref().map_or((0, 0), |panel| {
        processes::metrics(panel, state.width.max(1), composer::panel_room(state))
    })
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
    let Some(index) = (caret + 1..frame.live.len()).rev().find(|&i| {
        frame.live[i]
            .spans
            .first()
            .is_some_and(|s| s.style == super::theme::HAIRLINE && s.text.starts_with('─'))
    }) else {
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
