pub(in crate::tui) mod agents;
mod ask;
mod commands;
mod composer;
mod footer;
mod goal;
mod information;
mod menus;
pub(super) mod opening;
mod panel;
mod permission;
pub(super) mod processes;
mod quit;
mod references;
mod routing;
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
    Chrome { lines, cursor }
}

#[cfg(test)]
pub fn frame(state: &State, model: &str, directory: &str) -> Frame {
    if let Some(frame) = agents::inside(state) {
        return frame;
    }
    let mut history = state.rows();
    let end = state.settled_len();
    let pending = history.split_off(end);
    let mut frame = lower(
        state,
        model,
        directory,
        opening::rows(state, state.width.max(2))
            .into_iter()
            .chain(history.iter().flatten().cloned())
            .chain(pending.into_iter().flatten())
            .collect(),
        state.height,
    );
    frame.header = opening::rows(state, state.width.max(2));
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

pub(super) fn panel_open(state: &State) -> bool {
    state.quitting.is_some()
        || state.processes.is_some()
        || state.agents_panel.is_some()
        || state.ask_panel.is_some()
        || state.permission.is_some()
        || state.todo_panel.is_some()
        || state.goal_sheet.is_some()
        || state.goal_confirmation.is_some()
        || state.selector.is_some()
        || state.information.is_some()
        || state.suggestions.panel
}

pub(super) fn chrome_height(state: &State) -> usize {
    if state.height >= 12 && panel_open(state) {
        let cap = state.height * 2 / 3;
        let columns = state.width.max(1);
        if let Some(pending) = &state.permission {
            cap.max(permission::floor(pending, columns))
        } else if let Some(shown) = &state.goal_confirmation {
            cap.max(goal::floor(shown, columns) + composer::kept_row(state, true))
        } else {
            cap
        }
    } else {
        state.height
    }
}

/// Where PgUp or PgDn leaves the request's call, when it does not fit the dock.
pub(super) fn permission_page(state: &State, back: bool) -> Option<usize> {
    permission::page(
        state.permission.as_ref()?,
        state.width.max(1),
        chrome_height(state).min(state.height),
        back,
    )
}

pub(super) fn goal_window(state: &State) -> Option<goal::Window> {
    Some(goal::window(
        state.goal_confirmation.as_ref()?,
        state.width.max(1),
        chrome_height(state)
            .min(state.height)
            .saturating_sub(composer::kept_row(state, true)),
    ))
}

pub(super) fn goal_sheet_capacity(state: &State) -> usize {
    composer::panel_room(state)
}

pub(super) fn goal_sheet_end(state: &State) -> usize {
    goal::inspection(state.goal.as_ref(), panel::text_width(state.width.max(1)))
        .len()
        .saturating_sub(composer::panel_room(state))
}

#[cfg(test)]
pub(super) fn capacity(state: &State, model: &str, directory: &str) -> usize {
    chrome(state, model, directory).capacity(state.height)
}

/// The draft's wrapping width in the composer.
pub(super) fn input_width(width: usize) -> usize {
    width.saturating_sub(3).max(1)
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

pub(super) fn todo_capacity(state: &State) -> usize {
    composer::panel_room(state)
}

/// Rows of the collaborator conversation open in `/agents`, and the rows shown.
pub(super) fn agents_inside_rows(state: &State) -> (usize, usize) {
    agents::inside_rows(state)
}

/// The frame inside a collaborator in `/agents`, which replaces the
/// conversation column and its chrome.
pub(super) fn agents_inside(state: &State) -> Option<Frame> {
    agents::inside(state)
}

/// Total and visible rows of the open process stream.
pub(super) fn process_log_rows(state: &State) -> (usize, usize) {
    state.processes.as_ref().map_or((0, 0), |panel| {
        processes::metrics(panel, state.width.max(1), composer::panel_room(state))
    })
}

/// The gap row while reading back: `↓` at column 0, in ACCENT once output
/// arrived after scrolling away, the rows below, and the way back as a
/// key ending two cells from the edge; the key drops first.
pub(super) fn reading_row(columns: usize, below: usize, fresh: bool) -> Line {
    use super::theme::{ACCENT, DIM, LIT};
    let mut line = Line::new("↓ ", if fresh { ACCENT } else { DIM }.bold());
    line.push(
        &format!("{below} row{} below", if below == 1 { "" } else { "s" }),
        DIM,
    );
    if fresh {
        line.push(" · ", DIM);
        line.push("new output", LIT);
    }
    let mut key = panel::keycap("Alt+End");
    key.push(" back to bottom", DIM);
    let end = columns.saturating_sub(2);
    let (left, right) = (
        super::text::cells(&line.plain()),
        super::text::cells(&key.plain()),
    );
    if left + 2 + right > end {
        return line.shortened(end.max(1));
    }
    line.push(&" ".repeat(end - left - right), DIM);
    line.append(key)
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
