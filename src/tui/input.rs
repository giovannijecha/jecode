use super::{
    App, Decoded, Feedback, Kind,
    selector::{Choice, Purpose},
    terminal::Key,
};

impl App {
    pub(super) fn input(&mut self, decoded: Decoded) -> Result<bool, String> {
        let escaped = matches!(&decoded, Decoded::Key(key) if key.code == 27);
        let exit = self.route(decoded)?;
        self.follow_commands(escaped);
        Ok(exit)
    }

    fn route(&mut self, decoded: Decoded) -> Result<bool, String> {
        // The quit question holds every key but reading the conversation.
        if self.state.quitting.is_some() {
            match &decoded {
                Decoded::Key(key) if key.alt() && !key.ctrl() && matches!(key.code, 35 | 36) => {}
                Decoded::Scroll(_) => {}
                Decoded::Key(key) => return Ok(self.quit_key(*key)),
                _ => return Ok(false),
            }
        }
        // Only typed sigils open a selector; pasted `$` and `@` stay text.
        let pasted = matches!(decoded, Decoded::Paste(_));
        let decoded = match decoded {
            // Only an explicitly typed shortcut can decide a request.
            Decoded::Text(text) if self.state.permission.is_some() => {
                self.permission_text(&text);
                return Ok(false);
            }
            Decoded::Paste(text) if self.permission_guarded() => {
                self.continue_draft(&text, false);
                return Ok(false);
            }
            Decoded::Paste(_) | Decoded::Error if self.state.permission.is_some() => {
                return Ok(false);
            }
            // Terminals deliver a file drop as a paste of its paths.
            // The process panel keeps typed and pasted text out of the hidden
            // draft.
            Decoded::Text(text) if self.state.processes.is_some() => {
                self.process_text(&text, false);
                return Ok(false);
            }
            Decoded::Paste(text) if self.state.processes.is_some() => {
                self.process_text(&text, true);
                return Ok(false);
            }
            Decoded::Error if self.state.processes.is_some() => {
                self.warn("Input exceeds 1 MiB · terminal input rejected");
                return Ok(false);
            }
            Decoded::Text(text) | Decoded::Paste(text) if self.state.agents_panel.is_some() => {
                self.agents_text(&text);
                return Ok(false);
            }
            Decoded::Text(text) if self.state.ask_panel.is_some() => {
                self.ask_text(&text, false);
                return Ok(false);
            }
            Decoded::Paste(text) if self.state.ask_panel.is_some() => {
                self.ask_text(&text, true);
                return Ok(false);
            }
            Decoded::Text(text) | Decoded::Paste(text)
                if self.state.goal_confirmation.is_some() =>
            {
                self.goal_text(&text, pasted);
                return Ok(false);
            }
            Decoded::Error if self.state.goal_confirmation.is_some() => return Ok(false),
            // A read-only sheet has nothing to type into and leaves the hidden draft alone.
            Decoded::Text(_) | Decoded::Paste(_)
                if self.state.todo_panel.is_some()
                    || self.state.goal_sheet.is_some()
                    || self.state.information.is_some() =>
            {
                return Ok(false);
            }
            Decoded::Error if self.state.agents_panel.is_some() => {
                self.warn("Input exceeds 1 MiB · agent filter unchanged");
                return Ok(false);
            }
            Decoded::Error
                if self.state.ask_panel.is_some()
                    || self.state.todo_panel.is_some()
                    || self.state.goal_sheet.is_some()
                    || self.state.information.is_some() =>
            {
                self.warn("Input exceeds 1 MiB · panel input unchanged");
                return Ok(false);
            }
            Decoded::Paste(text) => {
                if self.state.selector.is_none()
                    && self.deletion_job.is_none()
                    && let Some(paths) = crate::attachments::paths::dropped(&text)
                {
                    self.state.feedback_input(true);
                    self.attach(super::attach::Source::Paths(paths));
                    return Ok(false);
                }
                Decoded::Text(text)
            }
            decoded => decoded,
        };
        let key = match decoded {
            Decoded::Scroll(amount) => {
                self.scroll(amount);
                return Ok(false);
            }
            Decoded::Error => {
                self.state.feedback_input(true);
                self.warn("Input exceeds 1 MiB · insertion rejected, your draft was kept");
                return Ok(false);
            }
            Decoded::Text(text) | Decoded::Paste(text) => {
                if self.deletion_job.is_some() && self.state.selector.is_some() {
                    return Ok(false);
                }
                self.state.feedback_input(true);
                if let Some(selector) = &mut self.state.selector {
                    if selector.cancel_delete() && !selector.searchable {
                        return Ok(false);
                    }
                    if selector.accepts_text() {
                        if !selector.editor.insert(&text) {
                            self.warn("Input exceeds 1 MiB · insertion rejected");
                        } else {
                            self.state.selector.as_mut().unwrap().refresh();
                        }
                    } else if text.len() == 1
                        && let Some(number) = text.chars().next().and_then(|ch| ch.to_digit(10))
                    {
                        let choice = selector
                            .filtered
                            .get(number.saturating_sub(1) as usize)
                            .filter(|_| number > 0)
                            .map(|hit| selector.options[hit.index].choice);
                        if let Some(choice) = choice {
                            self.choose(choice)?;
                        }
                    }
                } else if pasted || !self.type_reference(&text) {
                    self.continue_draft(&text, !pasted);
                }
                return Ok(false);
            }
            Decoded::Key(key) => key,
        };
        if self.direct_input_active() {
            return self.process_key(key);
        }
        self.state.feedback_input(false);
        if key.ctrl() && key.code == 81 {
            return Ok(self.quit());
        }
        if self.deletion_job.is_some() && (key.code == 27 || key.ctrl() && key.code == 67) {
            return Ok(false);
        }
        // Never reinterpret host scrolling shortcuts as editing or prompt history.
        if key.ctrl() && key.shift() && matches!(key.code, 33..=40) {
            return Ok(false);
        }
        if key.alt() && !key.ctrl() && matches!(key.code, 35 | 36) {
            // Inside an agent its conversation is the one on screen.
            if self.agents_inside() {
                self.agents_key(key);
                return Ok(false);
            }
            self.renderer.scroll(if key.code == 36 {
                super::viewport::Scroll::Start
            } else {
                super::viewport::Scroll::End
            });
            return Ok(false);
        }
        if self.inspect_key(key) {
            return Ok(false);
        }
        if self.state.permission.is_some() {
            self.permission_key(key);
            return Ok(false);
        }
        if self.state.processes.is_some() {
            return self.process_key(key);
        }
        if self.state.agents_panel.is_some() {
            self.agents_key(key);
            return Ok(false);
        }
        if self.state.ask_panel.is_some() {
            self.ask_key(key);
            return Ok(false);
        }
        if self.state.goal_confirmation.is_some() || self.state.goal_sheet.is_some() {
            self.goal_key(key);
            return Ok(false);
        }
        if self.state.todo_panel.is_some() {
            self.todo_key(key);
            return Ok(false);
        }
        if self.state.information.is_some() {
            if key.code == 27
                || key.ctrl() && key.code == 67
                || key.code == 13 && !key.ctrl() && !key.alt() && !key.shift()
            {
                self.state.information = None;
                return Ok(false);
            }
            if !key.ctrl() && !key.alt() && matches!(key.code, 33..=40) {
                super::view::scroll_information(&mut self.state, key.code);
            }
            return Ok(false);
        }
        if key.ctrl() && key.code == 67 {
            if self.state.selector.is_some() {
                self.close_selector();
            } else if self.state.history.cancel(&mut self.state.editor) {
                self.edited();
            } else if self.worker.is_some() || self.goal_observer.ready() {
                self.stop();
            } else if !self.state.editor.text.is_empty() {
                self.state.editor.take();
                self.state.feedback_input(true);
                self.edited();
            }
            return Ok(false);
        }
        if key.code == 27 {
            if self.state.selector.is_some() {
                self.close_selector();
            } else if self.state.suggestions.panel {
                self.state.suggestions.dismiss();
            } else if self.state.history.cancel(&mut self.state.editor) {
                self.edited();
            } else if self.worker.is_some() || self.goal_observer.ready() {
                self.stop_turn(Some("stopped with Esc"));
            }
            return Ok(false);
        }
        if self.state.selector.is_some() {
            return self.selector_key(key);
        }
        // Reached only while the composer holds the keys: everything that owns them, such
        // as a request or Ask, took them above.
        if key.code == 71 && key.ctrl() && !key.alt() && !key.shift() {
            self.open_commands();
            return Ok(false);
        }
        if !key.ctrl() && !key.alt() && matches!(key.code, 33 | 34) {
            self.renderer
                .scroll(super::viewport::Scroll::Page(key.code == 33));
            return Ok(false);
        }
        // Unix terminals deliver Ctrl+V, unlike Windows consoles, where it pastes text.
        // Option+V types a character on a Mac, such as `@` on a Czech keyboard.
        let image_key = key.alt() != key.ctrl() && (key.alt() || cfg!(unix));
        if image_key && key.code == 86 {
            // The clipboard is read only for this explicit shortcut.
            self.state.feedback_input(true);
            #[cfg(not(test))]
            let source = super::attach::Source::Clipboard;
            #[cfg(test)]
            let source = super::attach::Source::Image(
                self.clipboard_image
                    .take()
                    .unwrap_or_else(|| Err("The clipboard has no image".into())),
            );
            self.attach(source);
            return Ok(false);
        }
        if self.state.suggestions.visible && !key.ctrl() && !key.alt() {
            match key.code {
                38 | 40 => {
                    self.state.suggestions.move_selection(key.code == 38);
                    return Ok(false);
                }
                9 => {
                    if let Some(chosen) = self.state.suggestions.chosen() {
                        self.state.editor.replace(chosen.into());
                        self.state.feedback_input(true);
                        self.edited();
                    }
                    return Ok(false);
                }
                _ => {}
            }
        }
        let plain = !key.ctrl() && !key.alt() && !key.shift();
        if key.code == 9 && plain && self.retarget_reference() {
            return Ok(false);
        }
        match key.code {
            13 if !key.shift() && !key.alt() && !key.ctrl() => {
                self.typed = None;
                return self.submit();
            }
            112 if self.deletion_job.is_none() => self.help(),
            80 | 78 if key.ctrl() => {
                self.state
                    .history
                    .navigate(&mut self.state.editor, key.code == 80);
                self.state.feedback_input(true);
                self.edited();
            }
            38 if !key.ctrl()
                && !key.alt()
                && self.state.editor.text.is_empty()
                && !self.state.queue.is_empty() =>
            {
                self.take_draft();
            }
            38 | 40 if !key.ctrl() => {
                self.state.editor.vertical(
                    key.code == 38,
                    super::view::input_width(self.state.width),
                    true,
                );
                self.edited();
            }
            _ => self.edit_draft(key),
        }
        Ok(false)
    }

    /// Text typed (`typed`) or pasted into the chat draft, also while a request that
    /// arrived during the typing guards its answer.
    pub(super) fn continue_draft(&mut self, text: &str, typed: bool) {
        if !self.state.editor.compose(text, typed) {
            self.warn("Input exceeds 1 MiB · insertion rejected, your draft was kept");
        } else {
            self.typed = Some(std::time::Instant::now());
            self.edited();
            self.state.history.edited();
        }
    }

    /// An editing key on the chat draft.
    pub(super) fn edit_draft(&mut self, key: Key) {
        let before = self.state.editor.text.clone();
        if !self.state.editor.compose_key(key) {
            self.warn("Input exceeds 1 MiB · insertion rejected, your draft was kept");
        }
        if self.state.editor.text != before {
            self.typed = Some(std::time::Instant::now());
            self.state.feedback_input(true);
            self.edited();
            self.state.history.edited();
        }
    }

    fn scroll(&mut self, amount: i16) {
        if self.deletion_job.is_some() {
            return;
        }
        if self.state.processes.is_some() {
            self.process_scroll(amount);
        } else if self.state.agents_panel.is_some() {
            self.agents_scroll(amount);
        } else if self.state.ask_panel.is_some() {
            self.ask_scroll(amount);
        } else if self.state.quitting.is_none()
            && self.state.permission.is_none()
            && (self.state.goal_confirmation.is_some() || self.state.goal_sheet.is_some())
        {
            self.goal_scroll(isize::from(amount));
        } else if self.state.todo_panel.is_some() {
            self.todo_scroll(amount);
        } else if self.state.information.is_some() {
            for _ in 0..amount.unsigned_abs().min(30) {
                super::view::scroll_information(&mut self.state, if amount < 0 { 38 } else { 40 });
            }
        } else if let Some(menu) = &mut self.state.selector {
            for _ in 0..amount.unsigned_abs().min(30) {
                menu.move_selection(amount < 0);
            }
        } else {
            self.renderer
                .scroll(super::viewport::Scroll::Rows(amount.into()));
        }
    }

    fn selector_key(&mut self, key: Key) -> Result<bool, String> {
        if self.deletion_job.is_some() {
            return Ok(false);
        }
        if self.reference_key(key) {
            return Ok(false);
        }
        if key.code == 68 && key.ctrl() && !key.alt() && !key.shift() {
            if !self.revoke_grant() {
                self.state.selector.as_mut().unwrap().toggle_delete();
            }
            return Ok(false);
        }
        let menu = self.state.selector.as_mut().unwrap();
        match key.code {
            38 | 40 => menu.move_selection(key.code == 38),
            9 if !key.shift() && !key.alt() && !key.ctrl() && menu.delete_target().is_none() => {
                if let Purpose::Sessions {
                    failure: Some((id, reason)),
                    ..
                } = &menu.purpose
                {
                    self.state.information = Some(super::information::Information::new(
                        "Deletion details".into(),
                        vec![
                            ("Session".into(), id.clone()),
                            ("Error".into(), reason.clone()),
                        ],
                    ));
                }
            }
            13 if !key.shift() && !key.alt() && !key.ctrl() => {
                if matches!(menu.purpose, Purpose::Mcp(super::mcp::Panel::Field(_))) {
                    self.save_mcp_field();
                } else if matches!(menu.purpose, Purpose::Lsp(super::lsp::Panel::Field(_))) {
                    self.save_lsp_field();
                } else if matches!(menu.purpose, Purpose::Key(_)) {
                    self.save_key();
                } else if matches!(menu.purpose, Purpose::AutoCompact) {
                    self.save_auto_compact();
                } else if let Some(Choice::Command(index)) = menu.chosen() {
                    return self.run_command(index);
                } else if let Some(choice) = menu.chosen() {
                    self.choose(choice)?;
                } else {
                    if !self.mcp_empty_enter() {
                        self.lsp_empty_enter();
                    }
                }
            }
            _ if menu.accepts_text() => {
                let before = menu.editor.text.clone();
                menu.editor.key(key);
                if before != menu.editor.text {
                    menu.refresh();
                    self.state.feedback_input(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }

    pub(super) fn edited(&mut self) {
        self.state.suggestions.refresh(&self.state.editor.text);
    }

    /// Up in an empty composer takes the pending draft back for editing;
    /// Enter queues it again. Nothing changes once the agent accepted it.
    fn take_draft(&mut self) {
        if let Some(draft) = self.state.queue.take() {
            self.state.editor = draft;
            self.state.feedback_input(true);
            self.edited();
            self.capture_input();
        }
    }
    pub(super) fn warn(&mut self, text: &str) {
        self.state.notify(Feedback::result(
            Kind::Warning,
            self.archive.redactor.text(text),
        ));
    }
    pub(super) fn stop(&mut self) {
        self.stop_turn(Some("stopped with Ctrl+C"));
    }

    pub(super) fn stop_turn(&mut self, goal_reason: Option<&str>) {
        let cancel = self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.finished())
            && !self
                .state
                .activity
                .as_ref()
                .is_some_and(|activity| activity.stopping);
        if cancel {
            self.collaboration_auto_resume = false;
            self.collaboration_return_pending = false;
            self.process_auto_resume = false;
            self.state.clear_notice();
        }
        // A Goal can already be ready for another turn even when no worker
        // needs cancelling. Stop it without marking the finished turn stopped.
        if let Some(reason) = goal_reason
            && (cancel || self.goal_observer.ready())
        {
            self.pause_goal_for_stop(reason, !cancel);
        }
        if !cancel {
            return;
        }
        self.worker.as_ref().unwrap().cancel();
        if let Some(activity) = &mut self.state.activity {
            activity.stopping = true;
        }
        self.state.status = "Stopping...".into();
    }
    pub(super) fn close_selector(&mut self) {
        // These sheets never touched the draft, which returns as it stood.
        if self.state.selector.as_ref().is_some_and(|menu| {
            matches!(
                menu.purpose,
                Purpose::Commands { .. } | Purpose::Skills { .. } | Purpose::Files(_)
            )
        }) {
            self.state.selector = None;
            return;
        }
        if self.close_lsp_panel() {
            return;
        }
        if self.close_mcp_panel() {
            return;
        }
        if self
            .state
            .selector
            .as_mut()
            .is_some_and(|menu| menu.cancel_delete())
        {
            return;
        }
        if self.copy_selector_open() {
            self.state.selector = None;
            self.copy_targets.clear();
            return;
        }
        if self.close_provider_panel() || self.close_permissions_menu() {
            return;
        }
        drop(self.job.take());
        if self.settings_parent.is_some() {
            self.cancel_setting();
            return;
        }
        if self
            .state
            .selector
            .as_ref()
            .is_some_and(|menu| matches!(menu.purpose, Purpose::Sessions { .. }))
        {
            self.state.selector = None;
            self.state.status = "Ready".into();
            return;
        }
        self.state.selector = None;
        self.cancel_setting();
    }
}
