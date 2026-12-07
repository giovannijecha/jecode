//! Fit the status row's facts and right-hand actions within terminal cells.

use super::panel;
use crate::tui::{
    line::Line,
    theme::{BODY, DIM},
};

/// The narrowest a lone fact is shortened to before it drops.
const FACT_MIN: usize = 6;
/// The narrowest a label is shortened to so its first fact fits.
const LABEL_MIN: usize = 12;
/// What precedes the label: the two-cell glyph and its gap.
const GLYPH_CHROME: usize = 3;

/// `glyph label`; the glyph column is two cells, so labels line up across states.
fn headed(glyph: Line, label: Line) -> Line {
    let mut line = glyph;
    line.push(" ", BODY);
    line.append(label)
}

/// The label, then as many facts as fit before the key and Goal tag.
/// Facts yield first, then the tag, then the action key.
/// A long label yields room to the first fact down to half the row, so a
/// cause stays readable; a lone first fact is shortened rather than dropped
/// while it can be read.
pub(super) fn fitted(
    glyph: Line,
    label: Line,
    facts: Vec<Line>,
    key: Option<Line>,
    tag: Option<&Line>,
    columns: usize,
) -> Line {
    let joined = |kept: &[Line]| {
        let mut line = Line::default();
        for (index, fact) in kept.iter().enumerate() {
            if index > 0 {
                line.push(" · ", DIM);
            }
            line = line.append(fact.clone());
        }
        line
    };
    let label_cells = panel::cells(&label);
    let key = key.as_ref();
    let candidates = [(key, tag), (key, None), (None, tag), (None, None)];
    for (key, tag) in candidates {
        let key_room = key.map_or(0, |key| panel::cells(key) + 2);
        let tag_room = tag.map_or(0, |tag| {
            panel::cells(tag) + if key.is_some() { 3 } else { 2 }
        });
        let room = columns.saturating_sub(2 + key_room + tag_room);
        let minimum = if key.is_some() && facts.is_empty() {
            label_cells
        } else {
            LABEL_MIN.min(label_cells)
        };
        if tag.is_some() && room < GLYPH_CHROME + minimum {
            continue;
        }
        let wanted = facts.first().map_or(0, |first| {
            GLYPH_CHROME + label_cells + 2 + panel::cells(first)
        });
        let cut = wanted.saturating_sub(room);
        let kept = label_cells.saturating_sub(cut).max(LABEL_MIN.max(room / 2));
        // A cut that neither lets the fact fit nor frees a readable span
        // only costs the label its last letters.
        let worth = kept + cut <= label_cells
            || label_cells.saturating_sub(kept) >= FACT_MIN
            || GLYPH_CHROME + label_cells > room;
        let mut row = if cut > 0 && worth {
            headed(glyph.clone(), label.shortened(kept))
        } else {
            headed(glyph.clone(), label.clone())
        };
        if tag.is_some() && panel::cells(&row) > room {
            row = headed(glyph.clone(), label.shortened(room - GLYPH_CHROME));
        }
        let used = panel::cells(&row);
        if key.is_some() && used > room {
            continue;
        }
        let space = room.saturating_sub(used + 2);
        let kept = (0..=facts.len())
            .rev()
            .find(|&count| count == 0 || panel::cells(&joined(&facts[..count])) <= space)
            .unwrap_or(0);
        if kept > 0 {
            row.push("  ", BODY);
            row = row.append(joined(&facts[..kept]));
        } else if let Some(first) = facts.first().filter(|_| space >= FACT_MIN) {
            row.push("  ", BODY);
            row = row.append(first.shortened(space));
        }
        let right = columns.saturating_sub(2);
        if let Some(key) = key {
            let end = right - tag.map_or(0, |tag| panel::cells(tag) + 3);
            row = with_trailing(row, key, end);
        }
        if let Some(tag) = tag {
            row = with_trailing(row, tag, right);
        }
        return row.shortened(columns);
    }
    headed(glyph, label).shortened(columns)
}

pub(super) fn with_trailing(mut row: Line, trailing: &Line, end: usize) -> Line {
    let gap = end.saturating_sub(panel::cells(&row) + panel::cells(trailing));
    row.push(&" ".repeat(gap), BODY);
    row.append(trailing.clone())
}
