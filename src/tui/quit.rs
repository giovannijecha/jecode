use super::{App, terminal::Key};

impl App {
    /// Ctrl+Q quits at once when idle; a running turn, background process or
    /// working collaborator asks first. Persistent launches keep running, so
    /// they never ask. Returns whether to quit.
    pub(super) fn quit(&mut self) -> bool {
        let mut processes: Vec<_> = self
            .process_observer
            .processes()
            .unwrap_or_default()
            .into_iter()
            .filter(|process| process.active() && !process.persistent())
            .map(|process| {
                let command = process.command.lines().next().unwrap_or_default();
                (
                    self.archive.redactor.text(command),
                    format!("background process {}", process.id),
                )
            })
            .collect();
        // Quitting stops a collaborator mid-assignment; it resumes as unknown.
        processes.extend(
            self.state
                .collaboration
                .iter()
                .filter(|record| super::agents::working(record))
                .map(|record| {
                    (
                        self.archive
                            .redactor
                            .text(super::agents::value(record, "title")),
                        format!(
                            "agent {} {}",
                            super::agents::number(record, "number"),
                            super::agents::status(record)
                        ),
                    )
                }),
        );
        if self.worker.is_none() && processes.is_empty() {
            return true;
        }
        self.state.quitting = Some(processes);
        false
    }

    /// Enter or a second Ctrl+Q stops the work and quits; Esc or Ctrl+C
    /// cancels. Other keys wait for the answer.
    pub(super) fn quit_key(&mut self, key: Key) -> bool {
        let plain = !key.ctrl() && !key.alt() && !key.shift();
        if plain && key.code == 13 || key.ctrl() && key.code == 81 {
            self.state.quitting = None;
            if self.state.question.is_none() {
                self.stop_turn(None);
            }
            return true;
        }
        if key.code == 27 || key.ctrl() && key.code == 67 {
            self.state.quitting = None;
        }
        false
    }
}
