use super::{
    line::Line,
    render::Renderer,
    resize::Resize,
    state::State,
    transcript::Layout,
    view,
    viewport::{Scroll, Viewport},
};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const LAYOUT_BLOCKS: usize = 64;
/// Settled items the live tail may still draw while their blocks wait. A
/// longer backlog, such as opening a long conversation, holds the last page.
const LIVE_BACKLOG: usize = 16;

pub(super) struct Display {
    renderer: Renderer,
    resize: Resize,
    layout: Layout,
    viewport: Viewport,
    generation: Option<u64>,
    visible: Vec<Line>,
    working: bool,
    output_revision: Option<u64>,
    below: usize,
    fresh: bool,
    /// The active console screen, opened on the first frame.
    #[cfg(windows)]
    console: Option<std::fs::File>,
}

impl Display {
    pub fn new(size: (usize, usize)) -> Self {
        Self {
            renderer: Renderer::new(),
            resize: Resize::new(size),
            layout: Layout::default(),
            viewport: Viewport::default(),
            generation: None,
            visible: vec![],
            working: true,
            output_revision: None,
            below: 0,
            fresh: false,
            #[cfg(windows)]
            console: None,
        }
    }

    pub fn resized(&mut self, size: (usize, usize), now: Instant) {
        self.resize.observe(size, now);
    }
    pub fn reset(&mut self, size: (usize, usize)) {
        *self = Self::new(size);
    }
    /// Bind scroll input to the incoming conversation before its first draw.
    pub fn select(&mut self, generation: u64) {
        if self.generation == Some(generation) {
            return;
        }
        if self.generation.is_some() {
            self.viewport = Viewport::default();
        }
        self.visible.clear();
        self.generation = Some(generation);
        self.output_revision = None;
    }
    pub fn repaint(&mut self) {
        self.renderer.repaint();
    }
    pub fn reading(&self) -> bool {
        !self.viewport.following()
    }

    pub fn scroll(&mut self, request: Scroll) {
        self.viewport.scroll(request);
    }

    #[cfg(test)]
    pub fn back_to_bottom(&mut self) -> bool {
        if self.viewport.following() {
            return false;
        }
        self.viewport.scroll(Scroll::End);
        true
    }

    pub fn needs_draw(&self, state: &State, now: Instant) -> bool {
        state.width >= 2
            && state.height >= 2
            && (self.resize.due(now) || self.working && !self.resize.pending())
    }

    pub fn wait(&self, state: &State, now: Instant) -> Duration {
        if state.width < 2 || state.height < 2 {
            Duration::MAX
        } else if self.working && !self.resize.pending() {
            Duration::ZERO
        } else {
            self.resize.wait(now)
        }
    }

    pub fn draw(&mut self, state: &State, model: &str, directory: &str) -> Result<(), String> {
        let mut buffer = String::from("\x1b[?2026h");
        let prefix = buffer.len();
        self.update_into(state, model, directory, Instant::now(), &mut buffer);
        if buffer.len() > prefix {
            buffer.push_str("\x1b[?2026l");
            self.write_frame(&buffer)
                .map_err(|error| format!("Could not draw terminal: {error}"))?;
        }
        Ok(())
    }

    /// Writes one frame with a single console call where possible. Standard
    /// output splits console writes into small chunks, and ConPTY paints a
    /// synchronized frame that arrives in several writes only at its next
    /// tick, about 16 ms later. The adapter selects UTF-8 console output.
    fn write_frame(&mut self, frame: &str) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.flush()?;
        #[cfg(windows)]
        {
            if self.console.is_none() {
                self.console = std::fs::OpenOptions::new().write(true).open("CONOUT$").ok();
            }
            if let Some(console) = &mut self.console {
                return console.write_all(frame.as_bytes());
            }
        }
        stdout.write_all(frame.as_bytes())?;
        stdout.flush()
    }

    #[cfg(test)]
    pub(super) fn update(
        &mut self,
        state: &State,
        model: &str,
        directory: &str,
        now: Instant,
    ) -> String {
        let mut output = String::new();
        self.update_into(state, model, directory, now, &mut output);
        output
    }

    fn update_into(
        &mut self,
        state: &State,
        model: &str,
        directory: &str,
        now: Instant,
        output: &mut String,
    ) {
        if state.width < 2 || state.height < 2 {
            return;
        }
        self.select(state.generation);
        if self
            .output_revision
            .is_some_and(|previous| previous != state.output_revision)
        {
            self.viewport.new_output();
        }
        self.output_revision = Some(state.output_revision);
        let columns = state.width;
        let chrome = view::chrome(state, model, directory);
        let reading_capacity = chrome.capacity(state.height, true);
        let mut reading = self.reading();
        let dragging = self.resize.pending() && !self.resize.take_due(now);
        if !dragging {
            self.layout.prepare(state, columns, LAYOUT_BLOCKS);
            self.working = !self.layout.ready(state);
            // A rebuild in place keeps a whole page: blocks not yet drawn again
            // stay, and the tail stays live, so streaming, receipts and scrolling
            // never wait for the whole conversation.
            let held = self.layout.backlog(state) > LIVE_BACKLOG;
            if !held {
                self.layout.prepare_pending(state, 256);
                self.working |= !self.layout.pending_ready(state);
                let slice = self.viewport.page(
                    self.layout.settled_blocks(),
                    self.layout.pending_blocks(),
                    reading_capacity,
                    chrome.capacity(state.height, false),
                    self.layout.filling_history,
                );
                self.visible = slice.lines;
                reading = slice.reading;
                (self.below, self.fresh) = (slice.below, slice.fresh);
            }
        }
        // Keep the current page while it is held. Layout runs between input
        // polls, and resize never clears the caller's native scrollback.
        let mut lines: Vec<_> = self
            .visible
            .iter()
            .map(|line| {
                if !dragging
                    && !line.spans.iter().any(|span| span.text.contains('\n'))
                    && line.cells() <= columns
                {
                    line.clone()
                } else {
                    line.shortened(columns)
                }
            })
            .collect();
        if reading {
            lines.truncate(reading_capacity);
        }
        let mut frame = view::lower_with_chrome(lines, state.height, chrome);
        if reading {
            view::reading(&mut frame, state, self.below, self.fresh);
        }
        self.renderer
            .paint_into(&frame, state.width, state.height, output);
    }
}

#[cfg(test)]
mod tests;
