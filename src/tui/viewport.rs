use super::line::{Line, Origin};

#[derive(Clone, Copy)]
pub(super) enum Scroll {
    Rows(isize),
    Page(bool),
    Start,
    End,
}

#[derive(Clone, Copy)]
struct Anchor {
    block: usize,
    row: usize,
    origin: Option<Origin>,
}

#[derive(Default)]
pub(super) struct Viewport {
    anchor: Option<Anchor>,
    requests: Vec<Scroll>,
    fresh: bool,
}

pub(super) struct Slice {
    pub lines: Vec<Line>,
    pub reading: bool,
    /// Rows under the page while reading.
    pub below: usize,
    /// Output arrived after the reader scrolled away.
    pub fresh: bool,
}

impl Viewport {
    pub fn following(&self) -> bool {
        self.anchor.is_none()
    }
    /// Mark model output received while the reader was away from the tail.
    pub fn new_output(&mut self) {
        if self.anchor.is_some() {
            self.fresh = true;
        }
    }
    pub fn scroll(&mut self, request: Scroll) {
        if matches!(request, Scroll::Rows(0)) {
            return;
        }
        if matches!(request, Scroll::Start | Scroll::End) {
            // An absolute jump supersedes any moves waiting for older rows.
            self.requests.clear();
        }
        if let Scroll::Rows(amount) = request
            && let Some(Scroll::Rows(previous)) = self.requests.last_mut()
        {
            *previous = previous.saturating_add(amount);
        } else {
            self.requests.push(request);
        }
    }

    #[cfg(test)]
    pub fn view(&mut self, blocks: &[Vec<Line>], pending: &[Vec<Line>], height: usize) -> Slice {
        self.page(blocks, pending, height, height, false)
    }

    pub fn page(
        &mut self,
        blocks: &[Vec<Line>],
        pending: &[Vec<Line>],
        height: usize,
        tail_height: usize,
        filling_history: bool,
    ) -> Slice {
        if height == 0 {
            return Slice {
                lines: vec![],
                reading: !self.following(),
                below: 0,
                fresh: false,
            };
        }
        // Following the tail needs neither a row index nor the history length.
        let all = blocks.iter().chain(pending);
        if self.following() && self.requests.is_empty() {
            let mut lines: Vec<_> = all.flatten().rev().take(tail_height).cloned().collect();
            lines.reverse();
            return Slice {
                lines,
                reading: false,
                below: 0,
                fresh: false,
            };
        }
        let blocks: Vec<_> = all.collect();
        let mut starts = Vec::with_capacity(blocks.len() + 1);
        starts.push(0usize);
        for block in &blocks {
            starts.push(starts.last().unwrap().saturating_add(block.len()));
        }
        let total = *starts.last().unwrap();
        // A visible summary may use the separator row at the very bottom.
        // Count scroll distances in ordinary reading rows, not that extra row.
        let end = if total <= tail_height {
            0
        } else {
            total - height
        };
        let mut top = self
            .anchor
            .map_or(end, |anchor| {
                let Some(block) = blocks.get(anchor.block) else {
                    return end;
                };
                let row = anchor.origin.map_or(anchor.row, |origin| {
                    if block.get(anchor.row).and_then(|line| line.origin) == Some(origin) {
                        return anchor.row;
                    }
                    block
                        .iter()
                        .enumerate()
                        .filter_map(|(row, line)| {
                            line.origin
                                .filter(|candidate| *candidate <= origin)
                                .map(|_| row)
                        })
                        .next_back()
                        .unwrap_or(0)
                });
                starts[anchor.block] + row.min(block.len().saturating_sub(1))
            })
            .min(total.saturating_sub(1));
        let mut following = self.anchor.is_none();
        let mut applied = 0;
        let page = height.saturating_sub(1).max(1);
        for &request in &self.requests {
            // The first built row may not be the beginning of history. Keep
            // the first move that cannot yet fit and everything after it.
            if filling_history
                && match request {
                    Scroll::Start => true,
                    Scroll::Rows(amount) => amount < 0 && amount.unsigned_abs() > top,
                    Scroll::Page(true) => page > top,
                    _ => false,
                }
            {
                break;
            }
            applied += 1;
            match request {
                Scroll::Rows(amount) => {
                    top = top.saturating_add_signed(amount).min(end);
                    following = amount > 0 && top == end;
                }
                Scroll::Page(up) => {
                    top = if up {
                        top.saturating_sub(page)
                    } else {
                        top.saturating_add(page).min(end)
                    };
                    following = !up && top == end;
                }
                Scroll::Start => {
                    top = 0;
                    following = false;
                }
                Scroll::End => {
                    top = end;
                    following = true;
                }
            }
        }
        self.requests.drain(..applied);
        // A short conversation, a resize, or the last downward step can put
        // the anchored page at the actual bottom. Resume following there.
        if top == end {
            following = true;
        }
        let height = if following {
            top = total.saturating_sub(tail_height);
            tail_height
        } else {
            height
        };
        let first = starts
            .partition_point(|start| *start <= top)
            .saturating_sub(1);
        let mut lines = Vec::with_capacity(height);
        for (index, block) in blocks.iter().enumerate().skip(first) {
            let offset = top.saturating_sub(starts[index]);
            let left = height.saturating_sub(lines.len());
            lines.extend(block.iter().skip(offset).take(left).cloned());
            if lines.len() == height {
                break;
            }
        }
        if height > 0 && !following && first < blocks.len() {
            let row = top - starts[first];
            let shown = blocks[first].get(row).and_then(|line| line.origin);
            // Reflow keeps the reading position, so a row inside a long
            // paragraph survives repeated resizes; only scrolling moves it.
            let origin = match self.anchor {
                Some(anchor) if applied == 0 && anchor.block == first => anchor.origin.or(shown),
                _ => shown,
            };
            self.anchor = Some(Anchor {
                block: first,
                row,
                origin,
            });
        } else if following {
            self.anchor = None;
        }
        let reading = self.anchor.is_some();
        if !reading {
            self.fresh = false;
        }
        Slice {
            lines,
            reading,
            below: if reading {
                total.saturating_sub(top + height)
            } else {
                0
            },
            fresh: self.fresh,
        }
    }
}

#[cfg(test)]
mod tests;
