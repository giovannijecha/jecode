use super::Agent;
use crate::json::{self, Value};

impl Agent {
    /// Refresh the selector's entries and warnings together.
    pub fn skill_catalog(&mut self) -> (Vec<crate::skills::SkillInfo>, usize) {
        self.refresh_skills();
        (self.skills.list(), self.skills.warnings().len())
    }

    /// Where the user library lives, so the selector can refresh it during a turn.
    pub fn skill_directory(&self) -> Option<std::path::PathBuf> {
        self.skills.directory().map(Into::into)
    }

    pub(super) fn refresh_skills(&mut self) {
        if self.skills.refresh() {
            self.context.clear_measurement();
        }
    }

    pub(super) fn refresh_skills_during_turn(&mut self) {
        if self.skills.refresh_preserving_reads() {
            self.context.clear_measurement();
        }
    }

    pub(super) fn skill_instructions(&self) -> String {
        self.skills.instructions()
    }

    pub(super) fn skill_checkpoint_instructions(&self) -> String {
        let used = self.used_skills.iter().cloned().collect::<Vec<_>>();
        self.skills.checkpoint_instructions(&used)
    }

    pub(super) fn rebuild_used_skills(&mut self) {
        // Original messages survive native compaction and session resume. A
        // successful read receipt provides a durable reference without storing
        // the entire skill body in the dynamic system prompt.
        let messages = self.messages.lock().unwrap();
        self.used_skills.clear();
        for message in messages.iter() {
            if message.get("role").and_then(Value::as_str) != Some("tool") {
                continue;
            }
            let Some(receipt) = message
                .get("content")
                .and_then(Value::as_str)
                .and_then(|content| json::parse(content).ok())
            else {
                continue;
            };
            self.used_skills
                .extend(delivered(&receipt).map(str::to_owned));
        }
    }
}

/// Recorded tool results can also contain skill references in saved file groups.
/// A reference does not claim the model has seen the resource's text.
pub(super) fn delivered(result: &Value) -> impl Iterator<Item = &str> {
    let steps = result
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("result"));
    std::iter::once(result)
        .chain(steps)
        .flat_map(|item| {
            let files = item.get("files").and_then(Value::as_array);
            std::iter::once(item).chain(files.into_iter().flatten())
        })
        .flat_map(|item| {
            let single = item.get("skill_reference").and_then(Value::as_str);
            let saved = item
                .get("skill_references")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str);
            single.into_iter().chain(saved)
        })
        .filter_map(|reference| crate::skills::parse_reference(reference).ok())
        .map(|(name, _)| name)
}
