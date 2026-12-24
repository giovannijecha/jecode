//! Static instructions shared across conversations. Only capabilities select
//! sections; task data and the working directory never enter this cache.
use super::{Agent, processes::Resume};
use crate::mode::Mode;
use std::sync::OnceLock;

const CORE: &str = include_str!("prompts/CORE.md");
const PERSONA: &str = include_str!("prompts/PERSONA.md");
const COLLABORATOR: &str = include_str!("prompts/COLLABORATOR.md");
const INSPECT: &str = include_str!("prompts/INSPECT.md");
const FULL: &str = include_str!("prompts/FULL.md");
const PROCESSES: &str = include_str!("prompts/PROCESSES.md");
const BROWSER: &str = include_str!("prompts/BROWSER.md");
const TUI: &str = include_str!("prompts/TUI.md");
const PLAIN: &str = include_str!("prompts/PLAIN.md");
const SINGLE: &str = include_str!("prompts/SINGLE.md");

// Keep section boundaries independent of wording and trailing newlines.
fn join<const N: usize>(sections: [&str; N]) -> String {
    sections.map(str::trim).join("\n\n")
}

impl Agent {
    pub(super) fn native_prompt(&self, mode: Mode, browser: bool) -> &'static str {
        let role = if self.child { COLLABORATOR } else { PERSONA };
        // Inspect varies only by role. Each Full profile varies by browser.
        type Pair = [OnceLock<String>; 2];
        static ANALYSIS: Pair = [const { OnceLock::new() }; 2];
        static INTERACTIVE: Pair = [const { OnceLock::new() }; 2];
        static PLAIN_CHAT: Pair = [const { OnceLock::new() }; 2];
        static ONE_SHOT: Pair = [const { OnceLock::new() }; 2];
        static CHILD: Pair = [const { OnceLock::new() }; 2];
        let (cache, continuation) = match (mode, self.child, self.process_resume) {
            (Mode::Inspect, child, _) => {
                return ANALYSIS[usize::from(child)].get_or_init(|| join([CORE, role, INSPECT]));
            }
            (Mode::Full, true, _) => (&CHILD, SINGLE),
            (Mode::Full, false, Resume::Automatic) => (&INTERACTIVE, TUI),
            (Mode::Full, false, Resume::OnInput) => (&PLAIN_CHAT, PLAIN),
            (Mode::Full, false, Resume::None) => (&ONE_SHOT, SINGLE),
        };
        cache[usize::from(browser)].get_or_init(|| {
            if browser {
                join([CORE, role, FULL, PROCESSES, continuation, BROWSER])
            } else {
                join([CORE, role, FULL, PROCESSES, continuation])
            }
        })
    }
}

#[cfg(test)]
mod tests;
