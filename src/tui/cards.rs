//! A Trace is one quiet divider for adjacent tool calls, not their output. Only
//! the first item draws. Retain the individual records for replay and export.
use super::{
    line::Line,
    text,
    theme::{DIM, HAIRLINE},
};

// View state stays in the TUI. It is neither a provider argument nor session data.
#[derive(Default)]
pub struct Presentation {
    /// Turns and local commands separate groups, even after reindexing.
    pub trace_group: u64,
    /// Index of the one block that draws this group, rebuilt after removal.
    pub trace_start: usize,
    pub trace: Trace,
}

/// Counts completed tool calls in one contiguous run.
#[derive(Default)]
pub struct Trace {
    count: usize,
}

impl Trace {
    pub fn record(&mut self) {
        self.count += 1;
    }

    pub fn rows(&self, columns: usize) -> Vec<Line> {
        if self.count == 0 {
            return Vec::new();
        }
        let label = if self.count > 1 {
            format!("tool use · {}", self.count)
        } else {
            "tool use".into()
        };
        let label_cells = text::cells(&label);
        if columns >= label_cells + 4 {
            let fill = columns - (label_cells + 2);
            let left = fill / 2;
            let right = fill - left;
            let mut line = Line::new(&"─".repeat(left), HAIRLINE);
            line.push(&format!(" {label} "), DIM);
            line.push(&"─".repeat(right), HAIRLINE);
            vec![line]
        } else if columns >= label_cells {
            let pad = (columns - label_cells) / 2;
            let mut line = Line::default();
            if pad > 0 {
                line.push(&" ".repeat(pad), DIM);
            }
            line.push(&label, DIM);
            vec![line]
        } else {
            vec![Line::new(&label, DIM).shortened(columns)]
        }
    }
}
