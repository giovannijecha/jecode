use super::{Item, State};
use std::{collections::VecDeque, ops::Range};

const RECENT_TOOL_CHANGES: usize = 64;

#[derive(Default)]
pub struct ToolDetails {
    pub active: bool,
    pub(super) trace_group: u64,
    /// Changed item ranges; equal consecutive ranges share a record, even
    /// across a large read batch.
    changes: VecDeque<(Range<usize>, u64)>,
}

impl ToolDetails {
    fn next_group(&mut self) {
        self.trace_group = self.trace_group.wrapping_add(1);
    }

    /// Returns the items affected by every unseen revision. Old records merge
    /// instead of expiring; a layout older than all of them rebuilds all rows.
    pub(in crate::tui) fn changed_since(&self, revisions: u64) -> Option<Range<usize>> {
        let mut remaining = revisions;
        let mut changed: Option<Range<usize>> = None;
        for (range, count) in self.changes.iter().rev() {
            changed = Some(changed.map_or(range.clone(), |earlier| {
                earlier.start.min(range.start)..earlier.end.max(range.end)
            }));
            remaining = remaining.saturating_sub(*count);
            if remaining == 0 {
                return changed;
            }
        }
        None
    }
}

impl State {
    /// A run keeps its first block as its viewport anchor. Completing a call
    /// updates that block in constant space, even for long parallel batches.
    pub(super) fn index_tool(&mut self, index: usize) {
        let previous = index.checked_sub(1).and_then(|i| match &self.items[i] {
            Item::Tool {
                name, presentation, ..
            } if name != "ask_user" => Some((presentation.trace_group, presentation.trace_start)),
            _ => None,
        });
        if let Item::Tool {
            name, presentation, ..
        } = &mut self.items[index]
        {
            presentation.trace_start = previous
                .filter(|(group, _)| *group == presentation.trace_group && name != "ask_user")
                .map_or(index, |(_, start)| start);
            presentation.trace = Default::default();
        }
    }

    fn record_result(&mut self, index: usize) -> Option<usize> {
        let Item::Tool {
            name,
            result: Some(result),
            presentation,
            ..
        } = &self.items[index]
        else {
            return None;
        };
        if name == "ask_user" {
            return Some(index);
        }
        let start = presentation.trace_start;
        let priority = crate::tui::cards::priority(name, result);
        if let Item::Tool { presentation, .. } = &mut self.items[start] {
            presentation.trace.record(index, priority);
        }
        Some(start)
    }

    pub(super) fn completed_tool(&mut self, index: usize) {
        if let Some(start) = self.record_result(index) {
            self.tool_changed(start..start + 1);
        }
    }

    /// Items retained during recovery have new indices and a new layout generation.
    pub fn reindex_traces(&mut self) {
        for index in 0..self.items.len() {
            self.index_tool(index);
            self.record_result(index);
        }
    }

    /// Only `items` draw differently; later rows keep their layout.
    pub(super) fn tool_changed(&mut self, items: Range<usize>) {
        self.tool_revision = self.tool_revision.wrapping_add(1);
        if let Some((range, count)) = self.tool_details.changes.back_mut()
            && *range == items
        {
            *count = count.saturating_add(1);
            return;
        }
        // The oldest records merge, so a layout that fell behind still redraws
        // only the items that changed rather than the whole conversation.
        if self.tool_details.changes.len() == RECENT_TOOL_CHANGES
            && let Some((oldest, count)) = self.tool_details.changes.pop_front()
            && let Some((next, next_count)) = self.tool_details.changes.front_mut()
        {
            *next = oldest.start.min(next.start)..oldest.end.max(next.end);
            *next_count = next_count.saturating_add(count);
        }
        self.tool_details.changes.push_back((items, 1));
    }

    /// Local commands and compaction break adjacency without adding a row or ending a turn.
    pub(in crate::tui) fn separate_trace(&mut self) {
        self.close_tools();
        self.tool_details.next_group();
    }

    pub fn begin_tool_turn(&mut self) {
        self.tool_details.next_group();
        self.tool_details.active = true;
    }

    pub fn finish_tool_turn(&mut self) {
        if self.tool_details.active {
            self.tool_details.active = false;
            self.changed();
        }
    }
}

#[cfg(test)]
mod tests;
