use super::editor::Editor;
use crate::attachments::Prompt;
use crate::inbox::Inbox;
use std::collections::VecDeque;

/// Bounded session record of accepted prompts. Not a source of composer input.
#[derive(Default)]
pub struct History {
    prompts: VecDeque<Prompt>,
}

impl History {
    pub fn snapshot(&self) -> Vec<Prompt> {
        self.prompts.iter().cloned().collect()
    }

    pub fn withdraw(&mut self, prompts: &[Prompt]) {
        let count = prompts.iter().filter(|prompt| is_prompt(prompt)).count();
        self.prompts
            .truncate(self.prompts.len().saturating_sub(count));
    }

    pub fn restore(&mut self, prompts: Vec<Prompt>) {
        self.prompts = prompts
            .into_iter()
            .filter(is_prompt)
            .rev()
            .take(50)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
    }

    pub fn draft<'a>(&'a self, editor: &'a Editor) -> &'a Editor {
        editor
    }

    pub fn record(&mut self, prompt: impl Into<Prompt>) {
        let prompt = prompt.into();
        if !is_prompt(&prompt) {
            return;
        }
        self.prompts.push_back(prompt);
        if self.prompts.len() > 50 {
            self.prompts.pop_front();
        }
    }

    pub fn submitted(&mut self, editor: &mut Editor) {
        *editor = Editor::default();
    }
}

fn is_prompt(prompt: &Prompt) -> bool {
    !prompt.attachments.is_empty()
        || (!prompt.text.trim().is_empty() && !prompt.text.trim_start().starts_with('/'))
}

/// Why a second message waits in the composer.
pub const PENDING: &str = "A draft is already pending · ↑ in an empty composer edits it";

/// The one pending draft. A queued draft lives in the inbox shared with the
/// agent, which takes ordinary messages while it works; a paused draft stays
/// local until the user takes it back.
#[derive(Default)]
pub struct Queue {
    inbox: Inbox,
    pub paused: Option<Editor>,
    // The inbox owns acceptance and carries expanded prompts. This editor is
    // only a presentation for its one pending entry, never a source of input.
    folded: Option<Editor>,
}

impl Queue {
    pub fn new(inbox: Inbox) -> Self {
        Self {
            inbox,
            ..Self::default()
        }
    }

    pub fn inbox(&self) -> &Inbox {
        &self.inbox
    }

    pub fn is_empty(&self) -> bool {
        self.paused.is_none() && !self.has_queued()
    }

    /// A paused draft waits for the user, even when automatic work is resumed.
    pub fn has_queued(&self) -> bool {
        self.inbox.with(|entries| entries.len() > 0)
    }

    /// The pending draft's display text, and whether it is paused.
    pub fn pending(&self) -> Option<(String, bool)> {
        if let Some(paused) = &self.paused {
            return Some((paused.display(), true));
        }
        self.inbox.with(|entries| {
            entries.prompts().next().map(|prompt| {
                let text = self
                    .folded
                    .as_ref()
                    .map_or_else(|| prompt.display(), Editor::display);
                (text, false)
            })
        })
    }

    pub fn push(&mut self, prompt: impl Into<Prompt>) -> Result<(), String> {
        if !self.is_empty() {
            return Err(PENDING.into());
        }
        let prompt = prompt.into();
        self.inbox.with(|entries| entries.push(prompt))?;
        self.folded = None;
        Ok(())
    }

    /// The queued draft, for dispatch while the agent is idle.
    pub fn pop_front(&mut self) -> Option<Prompt> {
        self.folded = None;
        self.inbox.with(|entries| entries.pop_front())
    }

    /// Takes the pending draft back; `None` once the agent has accepted it.
    pub fn take(&mut self) -> Option<Editor> {
        self.paused.take().or_else(|| {
            let prompt = self.inbox.with(|entries| entries.pop_front())?;
            Some(self.restore(prompt))
        })
    }

    fn restore(&mut self, prompt: Prompt) -> Editor {
        if let Some(editor) = self.folded.take()
            && editor.prompt() == prompt
        {
            return editor;
        }
        let mut editor = Editor::default();
        editor.set(prompt);
        editor
    }

    /// Joins `draft` to the paused draft, after any text it already holds;
    /// alone, it stays paused with its caret.
    pub fn park(&mut self, draft: Editor) {
        if draft.prompt().is_empty() {
            return;
        }
        self.paused = Some(match self.paused.take() {
            Some(paused) => paused.join(draft),
            None => draft,
        });
    }

    /// Pauses a queued draft that has not joined the turn.
    pub fn pause(&mut self) {
        for prompt in self.inbox.with(|entries| entries.drain()) {
            let editor = self.restore(prompt);
            self.park(editor);
        }
    }

    /// Replaces the pending draft, as when another session opens.
    pub fn reset(&mut self, paused: Option<Editor>) {
        self.inbox.with(|entries| {
            entries.drain();
            entries.unacknowledged();
        });
        self.folded = None;
        self.paused = paused;
    }

    /// Passes the queued and paused drafts to `save` while the inbox is
    /// locked. The agent accepts only prompts captured here, and an accepted
    /// message cannot reappear in a later capture.
    pub fn capture<R>(
        &self,
        save: impl FnOnce(Vec<Prompt>, Option<crate::sessions::Draft>) -> R,
    ) -> R {
        let paused = self.paused.as_ref().map(draft);
        self.inbox.with(|entries| save(entries.record(), paused))
    }

    /// Queued prompts, oldest first.
    #[cfg(test)]
    pub fn messages(&self) -> Vec<Prompt> {
        self.inbox
            .with(|entries| entries.prompts().cloned().collect())
    }
}

impl super::App {
    /// Keep a folded draft only for withdrawal or a failed start. Never
    /// substitute it for the expanded prompt the agent receives.
    pub(super) fn submit_draft(&mut self) -> Result<bool, String> {
        if !self.state.editor.folded() {
            return self.submit();
        }
        let busy = self.busy();
        let editor = self.state.editor.clone();
        let result = self.submit()?;
        if !self.state.editor.text.is_empty() {
            // Preparation may have returned the original text synchronously.
            if !self.state.editor.folded() && self.state.editor.prompt() == editor.prompt() {
                self.state.editor = editor;
                self.edited();
            }
        } else if busy {
            if self.state.queue.has_queued() {
                self.state.queue.folded = Some(editor);
            }
        } else if let Some(submission) = &mut self.submission {
            submission.folded = Some(editor);
        }
        Ok(result)
    }
}

pub fn draft(editor: &Editor) -> crate::sessions::Draft {
    let mut draft = crate::sessions::Draft::from_prompt(editor.prompt());
    draft.cursor = editor.expanded_cursor(editor.cursor);
    draft
}

#[cfg(test)]
mod tests;
