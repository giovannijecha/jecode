use super::Layout;
use std::rc::Rc;

#[derive(Debug, Default)]
pub(super) struct Cache {
    source: String,
    columns: usize,
    labels: Vec<String>,
    layout: Rc<Layout>,
}

impl Cache {
    pub fn get(
        &mut self,
        source: &str,
        cursor: usize,
        columns: usize,
        labels: Vec<String>,
    ) -> Rc<Layout> {
        let columns = columns.max(4);
        let rebuild =
            self.columns != columns || self.labels != labels || self.layout.rows.is_empty();
        let edited = self.source != source;
        if rebuild || edited {
            if rebuild {
                self.layout = Rc::new(Layout::new(source, cursor, columns, &labels));
            } else {
                let common = self
                    .source
                    .bytes()
                    .zip(source.bytes())
                    .take_while(|(before, after)| before == after)
                    .count();
                // Start at the beginning of the edited logical line so word-wrapping
                // can pull shortened words back onto earlier visual rows and combining
                // marks stay joined across wrapped boundaries.
                let mut row = self
                    .layout
                    .rows
                    .partition_point(|row| row.positions[0].0 < common)
                    .saturating_sub(1);
                while row > 0 {
                    let start = self.layout.rows[row].positions[0].0;
                    if start > 0 && source.as_bytes().get(start - 1) == Some(&b'\n') {
                        break;
                    }
                    row -= 1;
                }
                Rc::make_mut(&mut self.layout).reflow(source, row, columns, &labels);
            }
            self.columns = columns;
            self.labels = labels;
            self.source.clear();
            self.source.push_str(source);
        }
        if self.layout.cursor != self.layout.cursor_position(cursor) {
            Rc::make_mut(&mut self.layout).move_cursor(cursor);
        }
        Rc::clone(&self.layout)
    }
}
