//! `/todo` reads the model's plan; the conversation shows only the call that
//! creates one.

use super::{App, editor::Editor, terminal::Key};
use crate::{
    json::Value,
    todo::{self, Phase, Plan},
};

#[derive(Default)]
pub struct Panel {
    pub filter: Editor,
    pub selected: usize,
    pub expanded: Option<String>,
    pub offset: usize,
}

impl Panel {
    pub fn filtered(&self, plan: &Plan, records: &[Value]) -> Vec<usize> {
        let query = self.filter.text.trim().to_lowercase();
        plan.tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                let owner = todo::owner(task, records);
                query.is_empty()
                    || [
                        &task.id,
                        &task.title,
                        &task.status,
                        &task.note,
                        task.agent.as_deref().unwrap_or(""),
                        &todo::owner_label(task, owner).unwrap_or_default(),
                        Phase::of(task, owner).word(false),
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn reset_filter(&mut self) {
        self.selected = 0;
        self.expanded = None;
        self.offset = 0;
    }
}

/// The plan as the transcript's own todo_list results left it, in call order.
/// It decides which calls create a plan and so have a conversation row.
#[derive(Default)]
pub struct Calls {
    plan: Option<Plan>,
}

impl Calls {
    pub fn creates(&self, arguments: &Value) -> bool {
        todo::creates(self.plan.as_ref(), arguments)
    }

    /// Both set and update return a complete snapshot. Never reconstruct
    /// tasks from update arguments: they contain only the changed fields.
    pub fn finished(&mut self, result: &Value) {
        if let Some(plan) = todo::plan_in(result) {
            self.plan = Some(plan);
        }
    }
}

impl App {
    /// A `todo_list` call finishes live before the turn ends. Keep its
    /// snapshot visible while the rest of the turn is still running.
    pub(super) fn refresh_todo(&mut self) -> bool {
        let live = self.state.todo_calls.plan.as_ref();
        let shown = self.state.todo_plan.as_ref();
        let messages = match self.archive.messages.try_lock() {
            Ok(messages) => messages,
            Err(std::sync::TryLockError::WouldBlock) => return false,
            Err(std::sync::TryLockError::Poisoned(error)) => panic!("{error}"),
        };
        // History may also be ahead of events when the worker finishes a batch.
        let saved = if messages.len() != self.todo_message_len {
            self.todo_message_len = messages.len();
            crate::todo::latest(&messages)
        } else {
            None
        };
        drop(messages);
        let latest = saved
            .as_ref()
            .into_iter()
            .chain(live)
            .max_by_key(|plan| plan.revision);
        let Some(plan) = latest.filter(|plan| shown.is_none_or(|old| old.revision < plan.revision))
        else {
            return false;
        };
        if let Some(panel) = &mut self.state.todo_panel {
            panel.expanded = None;
            panel.offset = 0;
            panel.selected = panel.selected.min(
                panel
                    .filtered(plan, &self.state.collaboration)
                    .len()
                    .saturating_sub(1),
            );
        }
        self.state.todo_plan = Some(plan.clone());
        self.state.changed();
        true
    }

    pub(super) fn open_todo(&mut self) {
        self.refresh_todo();
        self.state.close_panels();
        let selected = self
            .state
            .todo_plan
            .as_ref()
            .and_then(|plan| {
                plan.tasks.iter().position(|task| {
                    !Phase::of(task, todo::owner(task, &self.state.collaboration)).finished()
                })
            })
            .unwrap_or(0);
        self.state.todo_panel = Some(Panel {
            selected,
            ..Default::default()
        });
        self.state.changed();
    }

    pub(super) fn todo_scroll(&mut self, amount: i16) {
        let steps = usize::from(amount.unsigned_abs().min(30));
        if steps == 0 {
            return;
        }
        let Some(panel) = &mut self.state.todo_panel else {
            return;
        };
        let Some(plan) = &self.state.todo_plan else {
            return;
        };
        let filtered = panel.filtered(plan, &self.state.collaboration);
        let last = filtered.len().saturating_sub(1);
        let at = panel.selected.min(last);
        let next = if amount < 0 {
            at.saturating_sub(steps)
        } else {
            (at + steps).min(last)
        };
        if next != at {
            panel.selected = next;
            panel.expanded = None;
            panel.offset = 0;
        }
    }

    pub(super) fn todo_text(&mut self, text: &str) {
        if let Some(panel) = &mut self.state.todo_panel
            && panel.filter.insert(&text.replace('\n', " "))
        {
            panel.reset_filter();
        }
    }

    pub(super) fn todo_key(&mut self, key: Key) {
        let room = super::view::todo_dimensions(&self.state).1.max(1);
        let Some(panel) = &mut self.state.todo_panel else {
            return;
        };
        if key.code == 27 || key.ctrl() && key.code == 67 {
            panel.offset = 0;
            if panel.expanded.take().is_none() {
                self.state.todo_panel = None;
            }
            return;
        }
        if key.ctrl() || key.alt() {
            return;
        }
        if matches!(key.code, 8 | 37 | 39 | 46) {
            if panel.filter.key(key) && matches!(key.code, 8 | 46) {
                panel.reset_filter();
            }
            return;
        }
        let Some(plan) = &self.state.todo_plan else {
            return;
        };
        let filtered = panel.filtered(plan, &self.state.collaboration);
        let last = filtered.len().saturating_sub(1);
        let at = panel.selected.min(last);
        let Some(&i) = filtered.get(at) else { return };
        let task = &plan.tasks[i];
        let blocked = task.status == "blocked";
        if key.code == 13 {
            if blocked || task.note.is_empty() {
                return;
            }
            panel.offset = 0;
            if panel.expanded.take().is_none() {
                panel.expanded = Some(task.id.clone());
            }
            return;
        }
        let details = if blocked || panel.expanded.is_some() {
            super::view::todo::note(task, self.state.width).len()
        } else {
            0
        };
        // Page through a long reason before advancing past its task.
        let note_page = room.saturating_sub(1).max(1);
        let last_note = details.saturating_sub(note_page);
        panel.offset = panel.offset.min(last_note);
        if key.code == 34 && panel.offset < last_note {
            panel.offset = (panel.offset + note_page).min(last_note);
            return;
        }
        if key.code == 33 && panel.offset > 0 {
            panel.offset = panel.offset.saturating_sub(note_page);
            return;
        }
        let page = room.saturating_sub(details).max(1);
        let next = super::agents::position(at, key.code, page, last);
        if next != at {
            panel.selected = next;
            panel.expanded = None;
            panel.offset = 0;
        }
    }
}
