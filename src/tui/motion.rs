//! One motion clock and a shared shimmer band for live labels and the composer hint.
use super::{
    line::Line,
    text,
    theme::{S_BASE, S0, S1, S2},
};
use std::time::Duration;

/// One frame of motion.
pub const FRAME: Duration = Duration::from_millis(100);

/// The current frame, counted from the first call in this process. Tests
/// hold it at zero unless they set it, so plain text stays deterministic.
#[cfg(not(test))]
pub fn frame() -> usize {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let elapsed = EPOCH.get_or_init(std::time::Instant::now).elapsed();
    (elapsed.as_millis() / FRAME.as_millis()) as usize
}

#[cfg(test)]
thread_local! {
    static TEST_FRAME: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub fn frame() -> usize {
    TEST_FRAME.with(std::cell::Cell::get)
}

#[cfg(test)]
pub fn set_frame(frame: usize) {
    TEST_FRAME.with(|cell| cell.set(frame));
}

/// What animated rows show of time: the motion frame, the turn's elapsed
/// seconds and a retry countdown's seconds. The loop redraws an animation
/// only when this changes.
pub fn clock(state: &super::state::State) -> (usize, Option<u64>, Option<u64>) {
    let now = std::time::Instant::now();
    (
        frame(),
        state
            .activity
            .as_ref()
            .map(|activity| activity.elapsed().as_secs()),
        state
            .recovery
            .as_ref()
            .and_then(|recovery| recovery.until)
            .map(|until| until.saturating_duration_since(now).as_secs()),
    )
}

/// A scanner runs outside a turn: a waiting panel or idle progress.
pub fn loading(state: &super::state::State) -> bool {
    state.current_progress().is_some()
        || state
            .selector
            .as_ref()
            .is_some_and(|menu| matches!(menu.purpose, super::selector::Purpose::Loading))
}

const LEAD: usize = 4;

/// `label` with a five-cell band `S0 S1 S2 S1 S0` over `S_BASE`, one cell
/// per frame; the band enters and leaves past both ends.
pub fn shimmer(label: &str, frame: usize, bold: bool) -> Line {
    let cycle = text::cells(label) + 2 * LEAD;
    band(label, frame % cycle, bold)
}

fn band(label: &str, phase: usize, bold: bool) -> Line {
    let centre = phase as isize - LEAD as isize;
    let mut line = Line::default();
    let mut at = 0isize;
    for glyph in text::glyphs(label) {
        let style = match (at - centre).unsigned_abs() {
            0 => S2,
            1 => S1,
            2 => S0,
            _ => S_BASE,
        };
        line.push(glyph.text, if bold { style.bold() } else { style });
        at += glyph.cells as isize;
    }
    line
}

/// A single sweep per appearance of the empty, idle composer.
#[derive(Default, PartialEq)]
pub(super) enum WriteHint {
    #[default]
    Hidden,
    Moving {
        start: usize,
        phase: usize,
    },
    Still,
}

impl WriteHint {
    pub const LABEL: &str = "Write a message";

    /// Advance before painting so the final, unlit frame is drawn before we stop waking.
    pub fn advance(&mut self, width: usize, frame: usize) -> bool {
        let next = match *self {
            _ if width == 0 => Self::Hidden,
            Self::Hidden => Self::Moving {
                start: frame,
                phase: 0,
            },
            Self::Moving { start, .. } => {
                let phase = frame.saturating_sub(start);
                let cells = width.min(text::cells(Self::LABEL));
                // Stop when the trailing edge clears the last visible cell.
                if phase < LEAD + cells + 2 {
                    Self::Moving { start, phase }
                } else {
                    Self::Still
                }
            }
            Self::Still => return false,
        };
        let changed = *self != next;
        *self = next;
        changed
    }

    pub fn moving(&self) -> bool {
        matches!(self, Self::Moving { .. })
    }

    pub fn line(&self, label: &str) -> Line {
        match *self {
            Self::Moving { phase, .. } => band(label, phase, false),
            _ => Line::new(label, S_BASE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shimmer_band_moves_one_cell_per_frame_and_wraps() {
        // One style per glyph; equal neighbours share a span.
        let styles = |frame| {
            shimmer("Reading", frame, false)
                .spans
                .iter()
                .flat_map(|span| span.text.chars().map(move |_| span.style))
                .collect::<Vec<_>>()
        };
        // The centre starts four cells before the label.
        assert!(styles(0).iter().all(|style| *style == S_BASE));
        assert_eq!(styles(2)[0], S0);
        assert_eq!(styles(4)[..3], [S2, S1, S0]);
        assert_eq!(styles(7)[1..6], [S0, S1, S2, S1, S0]);
        assert_eq!(styles(4 + 7 + 8), styles(4));
        assert_eq!(shimmer("Reading", 4, false).plain(), "Reading");
        // A wide glyph counts its cells: `a` sits at cell 2.
        assert_eq!(shimmer("界a", 4, false).spans[1].style, S0);
    }
}
