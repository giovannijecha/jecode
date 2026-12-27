use super::{
    line::Line,
    theme::{BASE, BODY},
    view::Frame,
};

// Paint the full alternate screen by absolute position. Each cursor move
// cancels delayed wrapping after a row, including the bottom-right cell.
#[derive(Default)]
pub struct Renderer {
    previous: Vec<Line>,
    size: (usize, usize),
    cursor: Option<(usize, usize)>,
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets what is on screen, so the next frame paints every row: the inks changed.
    pub fn repaint(&mut self) {
        self.previous.clear();
        self.size = (0, 0);
    }

    #[cfg(test)]
    pub fn paint(&mut self, frame: &Frame, width: usize, height: usize) -> String {
        let mut output = String::new();
        self.paint_into(frame, width, height, &mut output);
        output
    }

    pub fn paint_into(&mut self, frame: &Frame, width: usize, height: usize, output: &mut String) {
        use std::fmt::Write;
        let resized = self.size != (width, height);
        if !resized && self.previous == frame.live && self.cursor == frame.cursor {
            return;
        }
        let columns = width.max(1);
        output.push_str("\x1b[?25l");
        if resized {
            let _ = write!(output, "\x1b[0m\x1b[{BODY};{BASE}m\x1b[2J");
            self.previous.clear();
        }
        let live_len = frame.live.len().min(height);
        for (row, line) in frame.live.iter().enumerate().take(live_len) {
            if resized || self.previous.get(row) != Some(line) {
                let _ = write!(
                    output,
                    "\x1b[{};1H\x1b[0m\x1b[{BODY};{BASE}m\x1b[2K",
                    row + 1
                );
                line.paint_into(columns, output);
                if row < self.previous.len() {
                    self.previous[row].clone_from(line);
                } else {
                    self.previous.push(line.clone());
                }
            }
        }
        let stale = if resized {
            height
        } else {
            self.previous.len().min(height)
        };
        if live_len < stale {
            let blank = Line::default().paint(columns);
            for row in live_len..stale {
                let _ = write!(
                    output,
                    "\x1b[{};1H\x1b[0m\x1b[{BODY};{BASE}m\x1b[2K{blank}",
                    row + 1
                );
            }
        }
        self.previous.truncate(live_len);
        let (row, column) = frame.cursor.unwrap_or((frame.composer, 0));
        let _ = write!(
            output,
            "\x1b[{};{}H",
            row.min(height.saturating_sub(1)) + 1,
            column.min(columns - 1) + 1
        );
        self.size = (width, height);
        self.cursor = frame.cursor;
    }

    #[cfg(test)]
    fn update(&mut self, frame: Frame, width: usize, height: usize) -> String {
        self.paint(&frame, width, height)
    }
}

#[cfg(test)]
mod tests;
