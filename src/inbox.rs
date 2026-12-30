//! Prompts submitted while the agent works, shared by the interface and the
//! agent. Queued prompts wait for the next turn by default; pressing Ctrl+T
//! (or pushing a steering update directly) marks an ordinary message to join
//! the active turn before its next model request. Local commands stay here
//! until the interface runs them while idle. One lock orders every change, so
//! a prompt is either accepted into the conversation or still pending, never
//! both.

use crate::attachments::Prompt;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Pending prompts an inbox can hold at once.
pub const LIMIT: usize = 8;

#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<Entries>>);

struct Entry {
    id: u64,
    prompt: Prompt,
    steer: bool,
}

#[derive(Default)]
pub struct Entries {
    items: VecDeque<Entry>,
    next: u64,
    /// Entries below this identifier are in the interface's saved input,
    /// which no longer holds them as composer text or a paused draft.
    recorded: u64,
    /// Accepted prompts the interface has not displayed yet.
    unacknowledged: VecDeque<Prompt>,
}

/// Local commands start with a slash and have no attachments.
fn ordinary(prompt: &Prompt) -> bool {
    !prompt.attachments.is_empty() || !prompt.text.trim_start().starts_with('/')
}

impl Inbox {
    /// Reads or changes entries under the lock.
    pub fn with<R>(&self, read: impl FnOnce(&mut Entries) -> R) -> R {
        read(&mut self.0.lock().unwrap())
    }

    /// Accepts deliverable ordinary messages in submission order. `accept`
    /// receives them and the entries that remain pending; if it fails, every
    /// message stays pending.
    pub fn accept(
        &self,
        accept: impl FnOnce(&[Prompt], Vec<Prompt>) -> Result<(), String>,
    ) -> Result<Vec<Prompt>, String> {
        self.with(|entries| entries.accept(accept))
    }
}

impl Entries {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn prompts(&self) -> impl Iterator<Item = &Prompt> {
        self.items.iter().map(|entry| &entry.prompt)
    }

    /// Enqueues a prompt marked for mid-turn delivery (steering).
    pub fn push(&mut self, prompt: Prompt) -> Result<(), String> {
        self.push_entry(prompt, true)
    }

    /// Enqueues a prompt to start the next turn unless promoted via `steer`.
    pub fn push_queued(&mut self, prompt: Prompt) -> Result<(), String> {
        self.push_entry(prompt, false)
    }

    fn push_entry(&mut self, prompt: Prompt, steer: bool) -> Result<(), String> {
        if self.items.len() >= LIMIT {
            return Err(format!(
                "Queue is full ({LIMIT} messages). Your draft was kept."
            ));
        }
        let id = self.next;
        self.next += 1;
        self.items.push_back(Entry { id, prompt, steer });
        Ok(())
    }

    /// Promotes pending ordinary prompts to join the active turn before its
    /// next model request. Returns whether any entry changed state.
    pub fn steer(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.items {
            if ordinary(&entry.prompt) && !entry.steer {
                entry.steer = true;
                changed = true;
            }
        }
        changed
    }

    pub fn steering(&self) -> bool {
        self.items
            .iter()
            .any(|entry| entry.steer && ordinary(&entry.prompt))
    }

    pub fn pop_front(&mut self) -> Option<Prompt> {
        self.items.pop_front().map(|entry| entry.prompt)
    }

    /// Removes every entry.
    pub fn drain(&mut self) -> Vec<Prompt> {
        self.items.drain(..).map(|entry| entry.prompt).collect()
    }

    /// Pending prompts for the interface's saved input. Only recorded
    /// entries can join a turn, so an accepted message never remains in
    /// another saved form.
    pub fn record(&mut self) -> Vec<Prompt> {
        self.recorded = self.next;
        self.prompts().cloned().collect()
    }

    /// Marks the oldest accepted prompts as displayed.
    pub fn acknowledge(&mut self, count: usize) {
        let count = count.min(self.unacknowledged.len());
        self.unacknowledged.drain(..count);
    }

    /// Accepted prompts whose notification never reached the interface.
    pub fn unacknowledged(&mut self) -> Vec<Prompt> {
        self.unacknowledged.drain(..).collect()
    }

    fn accept(
        &mut self,
        accept: impl FnOnce(&[Prompt], Vec<Prompt>) -> Result<(), String>,
    ) -> Result<Vec<Prompt>, String> {
        let ids = self.deliverable();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let (accepted, remaining): (Vec<_>, Vec<_>) =
            self.items.iter().partition(|entry| ids.contains(&entry.id));
        let prompts: Vec<_> = accepted
            .into_iter()
            .map(|entry| entry.prompt.clone())
            .collect();
        let remaining = remaining
            .into_iter()
            .map(|entry| entry.prompt.clone())
            .collect();
        accept(&prompts, remaining)?;
        self.items.retain(|entry| !ids.contains(&entry.id));
        self.unacknowledged.extend(prompts.iter().cloned());
        Ok(prompts)
    }

    /// Recorded ordinary messages explicitly marked for mid-turn steering.
    fn deliverable(&self) -> Vec<u64> {
        self.items
            .iter()
            .take_while(|entry| entry.id < self.recorded)
            .filter(|entry| entry.steer && ordinary(&entry.prompt))
            .map(|entry| entry.id)
            .collect()
    }
}

#[cfg(test)]
mod tests;
