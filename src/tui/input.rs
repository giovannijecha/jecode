use super::view::Interaction;
use super::{
    App, Decoded, Feedback, Kind,
    selector::{Choice, Purpose},
    terminal::Key,
};

impl App {
    pub(super) fn input(&mut self, decoded: Decoded) -> Result<bool, String> {
        if self.setup.is_some() {
            return Ok(self.setup_input(decoded));
        }
        // Terminals can repeat Ctrl+D without reporting key-up. Keep the
        // guard across asynchronous sign-out and replacement selectors.
        if matches!(&decoded, Decoded::Key(key) if key.ctrl() && key.code == 68) {
            if self.provider_delete_held {
                return Ok(false);
            }
        } else if !matches!(decoded, Decoded::Scroll(_) | Decoded::Error) {
            self.provider_delete_held = false;
        }
        let escaped = matches!(&decoded, Decoded::Key(key) if key.code == 27);
        let exit = self.route(decoded)?;
        self.follow_commands(escaped);
        Ok(exit)
    }

    fn route(&mut self, decoded: Decoded) -> Result<bool, String> {
        // The quit question holds every key but reading the conversation.
        if self.state.interaction() == Interaction::Quit {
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
            Decoded::Text(text) | Decoded::Paste(text)
                if self.state.interaction() == Interaction::Processes =>
            {
                self.process_text(&text);
                return Ok(false);
            }
            Decoded::Error if self.state.interaction() == Interaction::Processes => {
                self.warn("Input exceeds 1 MiB · process filter unchanged");
                return Ok(false);
            }
            Decoded::Text(text) | Decoded::Paste(text)
                if self.state.interaction() == Interaction::Agents =>
            {
                self.agents_text(&text);
                return Ok(false);
            }
            Decoded::Text(text) if self.state.interaction() == Interaction::Question => {
                self.ask_text(&text, false);
                return Ok(false);
            }
            Decoded::Paste(text) if self.state.interaction() == Interaction::Question => {
                self.ask_text(&text, true);
                return Ok(false);
            }
            Decoded::Text(text) | Decoded::Paste(text)
                if self.state.interaction() == Interaction::Todo =>
            {
                self.todo_text(&text);
                return Ok(false);
            }
            Decoded::Text(_) | Decoded::Paste(_)
                if self.state.interaction() == Interaction::Information =>
            {
                return Ok(false);
            }
            Decoded::Error if self.state.interaction() == Interaction::Agents => {
                self.warn("Input exceeds 1 MiB · agent filter unchanged");
                return Ok(false);
            }
            Decoded::Error
                if self.state.interaction() == Interaction::Question
                    || self.state.interaction() == Interaction::Todo
                    || self.state.interaction() == Interaction::Information =>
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
                if self.deletion_job.is_some() && self.state.interaction() == Interaction::Selector
                {
                    return Ok(false);
                }
                self.state.feedback_input(true);
                if let Some(selector) = &mut self.state.selector {
                    selector.cancel_delete();
                    if !pasted
                        && matches!(selector.purpose, Purpose::Settings)
                        && selector.editor.text.is_empty()
                        && let [digit @ b'1'..=b'5'] = text.as_bytes()
                    {
                        selector.selected = usize::from(*digit - b'1');
                        if let Some(choice) = selector.chosen() {
                            self.choose(choice)?;
                        }
                    } else if selector.accepts_text() {
                        if !selector.editor.insert(&text) {
                            self.warn("Input exceeds 1 MiB · insertion rejected");
                        } else {
                            self.state.selector.as_mut().unwrap().refresh();
                        }
                    }
                } else if pasted || !self.type_reference(&text) {
                    self.continue_draft(&text, !pasted);
                }
                return Ok(false);
            }
            Decoded::Key(key) => key,
        };
        self.state.feedback_input(false);
        if key.ctrl() && key.code == 81 {
            return Ok(self.quit());
        }
        if self.deletion_job.is_some() && (key.code == 27 || key.ctrl() && key.code == 67) {
            return Ok(false);
        }
        // Never reinterpret host scrolling shortcuts as editing or draft withdrawal.
        if key.ctrl() && key.shift() && matches!(key.code, 33..=40) {
            return Ok(false);
        }
        if key.alt() && !key.ctrl() && matches!(key.code, 35 | 36) {
            self.renderer.scroll(if key.code == 36 {
                super::viewport::Scroll::Start
            } else {
                super::viewport::Scroll::End
            });
            return Ok(false);
        }
        if self.state.interaction() == Interaction::Processes {
            return self.process_key(key);
        }
        if self.state.interaction() == Interaction::Agents {
            self.agents_key(key);
            return Ok(false);
        }
        if self.state.interaction() == Interaction::Question {
            self.ask_key(key);
            return Ok(false);
        }
        if self.state.interaction() == Interaction::Todo {
            self.todo_key(key);
            return Ok(false);
        }
        if self.state.interaction() == Interaction::Information {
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
            if self.state.interaction() == Interaction::Selector {
                self.close_selector();
            } else if self.state.interaction() == Interaction::Completion {
                self.state.suggestions.dismiss();
            } else if self.worker.is_some() {
                self.stop();
            } else {
                self.state.feedback_input(false);
            }
            return Ok(false);
        }
        if key.code == 27 {
            if self.state.interaction() == Interaction::Selector {
                self.close_selector();
            } else if self.state.suggestions.panel {
                self.state.suggestions.dismiss();
            } else if self.worker.is_some() {
                self.stop();
            }
            return Ok(false);
        }
        if self.state.interaction() == Interaction::Selector {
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
            80 | 78 if key.ctrl() => {}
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
        }
    }

    fn scroll(&mut self, amount: i16) {
        if self.deletion_job.is_some() {
            return;
        }
        if self.state.interaction() == Interaction::Processes {
            self.process_scroll(amount);
        } else if self.state.interaction() == Interaction::Agents {
            self.agents_scroll(amount);
        } else if self.state.interaction() == Interaction::Question {
            self.ask_scroll(amount);
        } else if self.state.interaction() == Interaction::Todo {
            self.todo_scroll(amount);
        } else if self.state.interaction() == Interaction::Information {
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
            let menu = self.state.selector.as_mut().unwrap();
            match menu.purpose {
                Purpose::Access => {
                    self.provider_delete_held = true;
                    if let Some(id) = menu.configured_key() {
                        self.remove_key(id);
                    }
                }
                Purpose::Accounts => {
                    self.provider_delete_held = true;
                    if let Some(Choice::Account(index)) = menu.chosen() {
                        self.start_sign_out(index);
                    }
                }
                Purpose::Sessions { .. } => menu.toggle_delete(),
                _ => {}
            }
            return Ok(false);
        }
        if key.code == 9 && !key.ctrl() && !key.alt() && !key.shift() {
            let menu = self.state.selector.as_ref().unwrap();
            if matches!(menu.purpose, Purpose::Accounts)
                && matches!(menu.chosen(), Some(Choice::Account(_)))
            {
                self.manage_usage();
            } else if !self.deletion_details() {
                self.model_tab()?;
            }
            return Ok(false);
        }
        let confirm = key.code == 13 && !key.shift() && !key.alt() && !key.ctrl();
        if confirm {
            // A new selection supersedes the previous validation warning.
            self.state.clear_notice();
        }
        let menu = self.state.selector.as_mut().unwrap();
        match key.code {
            38 | 40 => menu.move_selection(key.code == 38),
            _ if confirm => {
                if matches!(menu.purpose, Purpose::Key(_)) {
                    self.save_key();
                } else if matches!(menu.purpose, Purpose::AutoCompact) {
                    self.save_auto_compact();
                } else if let Some(Choice::Command(index)) = menu.chosen() {
                    return self.run_command(index);
                } else if let Some(choice) = menu.chosen() {
                    self.choose(choice)?;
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
        let cancel = self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.finished())
            && !self
                .state
                .activity
                .as_ref()
                .is_some_and(|activity| activity.stopping);
        if !cancel {
            return;
        }
        self.collaboration_auto_resume = false;
        self.collaboration_return_pending = false;
        self.process_auto_resume = false;
        self.state.clear_notice();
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
                Purpose::Commands { .. }
                    | Purpose::Skills { .. }
                    | Purpose::Files(_)
                    | Purpose::Mode { .. }
            )
        }) {
            self.state.selector = None;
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
        if let Some(previous) = self
            .state
            .selector
            .as_mut()
            .and_then(|menu| menu.previous.take())
        {
            self.state.selector = Some(*previous);
            return;
        }
        if self.close_provider_panel() {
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
