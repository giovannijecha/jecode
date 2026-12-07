use super::{App, Decision};
use crate::tui::{arrival, terminal::Key, view, viewport::Scroll};
use std::time::Instant;

impl App {
    pub(in crate::tui) fn goal_text(&mut self, text: &str, pasted: bool) {
        if self.goal_guarded() {
            self.continue_draft(text, !pasted);
        } else if !pasted {
            match text {
                "1" => self.decide_goal(Decision::Replace),
                "2" => self.decide_goal(Decision::Keep),
                _ => {}
            }
        }
    }

    fn goal_guarded(&mut self) -> bool {
        let Some(shown) = &mut self.state.goal_confirmation else {
            return false;
        };
        let holds = shown
            .guard
            .as_mut()
            .is_some_and(|guard| guard.holds(Instant::now()));
        if !holds {
            shown.guard = None;
        }
        holds
    }

    pub(in crate::tui) fn goal_key(&mut self, key: Key) {
        if self.state.goal_confirmation.is_none() {
            self.goal_sheet_key(key);
            return;
        }
        if key.code == 27 {
            self.decide_goal(Decision::Close);
            return;
        }
        if key.ctrl() && key.code == 67 {
            if self
                .state
                .goal_confirmation
                .as_ref()
                .is_some_and(|shown| shown.is_model())
            {
                self.stop();
            } else {
                self.decide_goal(Decision::Close);
            }
            return;
        }
        if !key.ctrl() && !key.alt() && matches!(key.code, 33 | 34) {
            if let Some(window) = view::goal_window(&self.state).filter(|window| window.end > 0) {
                let step = window.room.saturating_sub(1).max(1);
                self.goal_scroll(if key.code == 33 {
                    -(step as isize)
                } else {
                    step as isize
                });
            } else {
                self.renderer.scroll(Scroll::Page(key.code == 33));
            }
            return;
        }
        let plain = !key.ctrl() && !key.alt() && !key.shift();
        if (plain || key.code == 9 && key.shift() && !key.ctrl() && !key.alt())
            && arrival::navigation(key.code)
            && let Some(shown) = self
                .state
                .goal_confirmation
                .as_mut()
                .filter(|shown| shown.accepting_input)
        {
            shown.guard = None;
            if matches!(key.code, 9 | 38 | 40) {
                let back = key.code == 38 || key.shift();
                shown.focus = Some(match (shown.focus, key.code, back) {
                    (Some(focus), 9, _) => 1 - focus,
                    (Some(_), _, false) => 1,
                    _ => 0,
                });
            }
            return;
        }
        if self.goal_guarded() {
            // Like Ask, Enter is never consent while the typing guard holds.
            if !(plain && key.code == 13) {
                self.edit_draft(key);
            }
            return;
        }
        if plain && key.code == 13 {
            match self
                .state
                .goal_confirmation
                .as_ref()
                .and_then(|shown| shown.focus)
            {
                Some(0) => self.decide_goal(Decision::Replace),
                Some(1) => self.decide_goal(Decision::Keep),
                _ => {}
            }
        }
    }

    fn goal_sheet_key(&mut self, key: Key) {
        if key.code == 27 || key.ctrl() && key.code == 67 {
            self.state.goal_sheet = None;
            return;
        }
        if key.ctrl() || key.alt() {
            return;
        }
        let room = view::goal_sheet_capacity(&self.state).max(1);
        let end = view::goal_sheet_end(&self.state);
        let Some(offset) = &mut self.state.goal_sheet else {
            return;
        };
        let at = (*offset).min(end);
        *offset = match key.code {
            38 => at.saturating_sub(1),
            40 => (at + 1).min(end),
            33 => at.saturating_sub(room),
            34 => (at + room).min(end),
            36 => 0,
            35 => end,
            _ => return,
        };
    }

    pub(in crate::tui) fn goal_scroll(&mut self, amount: isize) {
        if let Some(window) = view::goal_window(&self.state) {
            if window.end > 0 {
                self.state.goal_confirmation.as_mut().unwrap().scroll =
                    Some(window.start.saturating_add_signed(amount).min(window.end));
            } else {
                self.renderer.scroll(Scroll::Rows(amount));
            }
        } else if let Some(offset) = self.state.goal_sheet {
            let end = view::goal_sheet_end(&self.state);
            self.state.goal_sheet = Some(offset.min(end).saturating_add_signed(amount).min(end));
        }
    }
}
