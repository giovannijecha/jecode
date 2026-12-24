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
        if mode == Mode::Inspect {
            static MAIN: OnceLock<String> = OnceLock::new();
            static CHILD_INSPECT: OnceLock<String> = OnceLock::new();
            let cache = if self.child { &CHILD_INSPECT } else { &MAIN };
            return cache.get_or_init(|| join([CORE, role, INSPECT]));
        }

        // Each Full profile has two variants, without and with browser.
        type Pair = [OnceLock<String>; 2];
        static INTERACTIVE: Pair = [const { OnceLock::new() }; 2];
        static PLAIN_CHAT: Pair = [const { OnceLock::new() }; 2];
        static ONE_SHOT: Pair = [const { OnceLock::new() }; 2];
        static CHILD: Pair = [const { OnceLock::new() }; 2];
        let (cache, continuation) = match (self.child, self.process_resume) {
            (true, _) => (&CHILD, SINGLE),
            (false, Resume::Automatic) => (&INTERACTIVE, TUI),
            (false, Resume::OnInput) => (&PLAIN_CHAT, PLAIN),
            (false, Resume::None) => (&ONE_SHOT, SINGLE),
        };
        cache[usize::from(browser)].get_or_init(|| {
            let mut prefix = join([CORE, role, FULL, PROCESSES, continuation]);
            if browser {
                prefix.push_str("\n\n");
                prefix.push_str(BROWSER.trim());
            }
            prefix
        })
    }
}

#[cfg(test)]
mod tests;
