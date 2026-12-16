use super::{
    App, Feedback, Kind,
    editor::Editor,
    selector::Selector,
    state::{Item, Recent},
};
use crate::{
    events::Event,
    sessions::{Draft, Input, Record},
};

impl App {
    /// A plain-chat staging list becomes visible composer elements when the
    /// session opens in the TUI. Clear staging only after the editor owns it.
    pub(super) fn restore_staged(&mut self) {
        let Some(handle) = self.persistence.clone() else {
            return;
        };
        let mut input = handle.snapshot().input;
        if input.staged.is_empty() {
            return;
        }
        let empty = self.state.editor.text.is_empty();
        let cursor = self.state.editor.cursor;
        self.state.editor.cursor = self.state.editor.text.len();
        for attachment in input.staged.drain(..) {
            self.state.editor.attach(attachment);
            self.state.editor.insert(" ");
        }
        self.state.editor.cursor = if empty {
            self.state.editor.text.len()
        } else {
            cursor
        };
        self.state.history.edited();
        self.edited();
        handle.input(input);
        self.persist_input(true);
    }

    pub(super) fn recent_sessions(&mut self) {
        let Some(handle) = &self.persistence else {
            return;
        };
        match handle.store().list() {
            Ok(listing) => {
                // Unreadable sessions outrank the hint, so the warning shows.
                if !listing.warnings.is_empty() {
                    let count = listing.warnings.len();
                    self.state.notify(
                        Feedback::result(
                            Kind::Warning,
                            format!(
                                "{count} saved {} could not be read",
                                if count == 1 { "session" } else { "sessions" }
                            ),
                        )
                        .action("/resume", "details"),
                    );
                }
                self.offer_recent(&listing.sessions);
            }
            Err(error) => self.warn(&error),
        }
    }

    /// The startup space offers other conversations until the first prompt.
    pub(super) fn offer_recent(&mut self, sessions: &[crate::sessions::Summary]) {
        let Some(handle) = &self.persistence else {
            return;
        };
        self.state.opening.recent = sessions
            .iter()
            .filter(|session| session.id != handle.id())
            .take(3)
            .map(|session| Recent {
                title: self.archive.redactor.text(&session.title),
                age: session.elapsed(),
            })
            .collect();
    }

    pub(super) fn capture_input(&self) {
        if self.deletion_job.is_some() {
            return;
        }
        let draft = super::drafts::draft;
        let editor = &self.state.editor;
        // Capturing also lets the agent accept the queued prompts, so it runs
        // with or without session storage.
        self.state.queue.capture(|queued, mut paused| {
            let Some(handle) = &self.persistence else {
                return;
            };
            if self.state.history.has_edited_recall() {
                paused = Some(paused.map_or_else(
                    || draft(editor),
                    |paused| Draft::from_prompt(paused.prompt().join(editor.prompt())),
                ));
            }
            handle.capture_input(Input {
                draft: draft(self.state.history.draft(editor)),
                staged: vec![],
                queued,
                paused,
                previous: None,
                history: self.state.history.snapshot(),
                question: self.state.ask_draft.clone(),
            });
        });
    }

    pub(super) fn persist_input(&mut self, immediate: bool) -> bool {
        if self.deletion_job.is_some() {
            return false;
        }
        if immediate {
            self.capture_input();
        }
        let Some(handle) = &self.persistence else {
            return false;
        };
        let result = if immediate {
            handle.flush().map(|()| true)
        } else {
            handle.flush_due_background()
        };
        match result {
            Err(error) => {
                let error = self.archive.redactor.text(&format!(
                    "Autosave failed: {error}. Session kept in memory."
                ));
                if self.save_error.as_ref() != Some(&error) {
                    self.state
                        .notify(Feedback::result(Kind::Error, error.clone()));
                    self.save_error = Some(error);
                    return true;
                }
            }
            Ok(true) => {
                self.save_error = None;
            }
            Ok(false) => {}
        }
        false
    }

    pub(super) fn open_sessions(&mut self) {
        self.state.clear_notice();
        self.state.information = None;
        let result = crate::session::delete::sessions(self.agent.as_ref().unwrap());
        match result {
            Ok((sessions, warnings)) => {
                let current = self.persistence.as_ref().unwrap().id();
                self.saved_sessions = sessions;
                if !warnings.is_empty() {
                    self.state.message(Kind::Warning, &warnings.join(" · "));
                }
                self.state.selector = Some(Selector::sessions(&self.saved_sessions, &current));
            }
            Err(error) => {
                self.local_start("/resume");
                self.local_finish(Kind::Error, &error, vec![]);
            }
        }
    }

    pub(super) fn resume_session(&mut self, id: &str) {
        if let Err(error) = self.resume_with_selection(id, &crate::cli::Selection::default()) {
            self.local_start(&format!("/resume {id}"));
            self.local_finish(Kind::Error, &error, vec![]);
        }
    }

    pub(super) fn resume_with_selection(
        &mut self,
        id: &str,
        selection: &crate::cli::Selection,
    ) -> Result<(), String> {
        self.cancel_copy();
        // A draft still in the composer, from the commands sheet, comes along.
        let carried = self.take_composer();
        self.capture_input();
        let result = crate::selection::resume(
            self.agent.as_mut().unwrap(),
            id,
            selection,
            &self.config.settings,
            &self.config.store,
        );
        match result {
            Ok(status) => {
                let agent = self.agent.as_ref().unwrap();
                self.archive = agent.archive();
                self.todo_message_len = usize::MAX;
                self.persistence = agent.sessions();
                let document = self.persistence.as_ref().unwrap().snapshot();
                let title = document.title();
                if self.state.items.is_empty() {
                    self.state.generation = self.state.generation.wrapping_add(1);
                    self.state.changed();
                } else {
                    self.state.clear();
                }
                self.pending_command = None;
                self.state.selector = None;
                self.state.activity = None;
                self.state.information = None;
                self.state.goal_sheet = None;
                self.state.goal_confirmation = None;
                self.state.clear_notice();
                // The last outcome belonged to the conversation just left.
                self.state.ending = None;
                self.state
                    .queue
                    .reset(document.input.paused.as_ref().map(|draft| {
                        let mut editor = Editor::default();
                        editor.set(draft.prompt());
                        editor.cursor = draft.cursor;
                        editor
                    }));
                self.state.effort = document.effort.name().into();
                self.collaboration_seen.clear();
                self.collaboration_receipt_calls.clear();
                self.collaboration_return_pending = false;
                self.collaboration_auto_resume = true;
                self.process_auto_resume = true;
                let mut turn_recorded = false;
                // Events recorded while a call ran followed its row live, so
                // they follow its record.
                let mut running = Vec::new();
                let mut waiting_processes = Vec::new();
                // MCP names come from one read of the connections, on demand.
                let mut connections: Option<Vec<crate::mcp::Connection>> = None;
                for record in document.records() {
                    let call_row = matches!(&record, Record::Tool { name, arguments, .. }
                        if name != "agent" || !super::agents::receipt_replaces_tool(arguments));
                    if !call_row && !matches!(record, Record::Collaboration { .. }) {
                        resume_collaboration(&mut self.state, &mut running, turn_recorded);
                    }
                    match record {
                        Record::TurnStart => {
                            self.state.begin_tool_turn();
                            turn_recorded = true;
                        }
                        Record::Text { role, text } => match role.as_str() {
                            "user" if text == crate::session::commands::INIT_PROMPT => {
                                self.state.message(Kind::User, "/init");
                            }
                            "user" => self.state.message(Kind::User, &text),
                            "assistant" => self.state.message(Kind::Assistant, &text),
                            _ => {}
                        },
                        Record::Question { request } => {
                            if !self.state.items.iter().any(|item| {
                                matches!(item,
                                Item::Tool { id, name, result: None, .. }
                                if id == &request.id && name == "ask_user")
                            }) {
                                self.state.event(Event::ToolStarted {
                                    arguments: request.arguments(),
                                    id: request.id,
                                    name: "ask_user".into(),
                                });
                            }
                        }
                        Record::Tool {
                            id,
                            name,
                            mut arguments,
                            summary,
                            result,
                            change,
                        } => {
                            if name == "mcp"
                                && let Some(label) = crate::mcp::connection_name(
                                    connections.get_or_insert_with(|| {
                                        self.config
                                            .store
                                            .path()
                                            .parent()
                                            .and_then(|home| {
                                                crate::mcp::Store::new(home.into()).list().ok()
                                            })
                                            .unwrap_or_default()
                                    }),
                                    &arguments,
                                )
                                && let crate::json::Value::Object(fields) = &mut arguments
                            {
                                fields.insert(
                                    "connection_name".into(),
                                    crate::json::Value::string(self.archive.redactor.text(&label)),
                                );
                            }
                            if name == "agent" && super::agents::receipt_replaces_tool(&arguments) {
                                if result
                                    .get("error")
                                    .and_then(crate::json::Value::as_str)
                                    .is_some()
                                {
                                    self.state.diagnostic(&self.archive.redactor.text(&summary));
                                }
                                continue;
                            }
                            if turn_recorded && !self.state.tool_details.active {
                                // A continuation's calls after an event
                                // recorded outside a turn.
                                self.state.begin_tool_turn();
                            }
                            if !self.state.items.iter().any(|item| {
                                matches!(item,
                                Item::Tool { id: existing, name: tool, result: None, .. }
                                if existing == &id && tool == &name)
                            }) {
                                self.state.event(Event::ToolStarted {
                                    id: id.clone(),
                                    name: name.clone(),
                                    arguments,
                                });
                            }
                            if let Some(change) = change {
                                self.state.event(Event::ToolChanged {
                                    id: id.clone(),
                                    change,
                                });
                            }
                            self.state.event(Event::ToolFinished {
                                id: id.clone(),
                                name,
                                summary,
                                result,
                            });
                            let mut remaining = Vec::new();
                            for (after, event) in waiting_processes.drain(..) {
                                if after == id {
                                    self.state.process_receipt(event);
                                } else {
                                    remaining.push((after, event));
                                }
                            }
                            waiting_processes = remaining;
                            resume_collaboration(&mut self.state, &mut running, turn_recorded);
                        }
                        Record::Local {
                            command,
                            result,
                            kind,
                            details,
                        } => {
                            self.state.close_tools();
                            self.state.items.push(Item::Local {
                                command,
                                result: Some(result),
                                details,
                                kind: match kind.as_str() {
                                    "error" => Kind::Error,
                                    "warning" => Kind::Warning,
                                    _ => Kind::Notice,
                                },
                            });
                        }
                        Record::ProcessUpdate { event }
                        | Record::ProcessFinished { event }
                        | Record::ProcessRootExited { event } => {
                            let event = self.archive.redactor.value(&event);
                            if event.get("in_turn") == Some(&crate::json::Value::Bool(false)) {
                                self.state.finish_tool_turn();
                            }
                            let after =
                                event.get("after_tool").and_then(crate::json::Value::as_str);
                            if let Some(after) = after
                                && !self.state.items.iter().any(
                                    |item| matches!(item, Item::Tool { id, .. } if id == after),
                                )
                            {
                                waiting_processes.push((after.to_owned(), event));
                            } else {
                                self.state.process_receipt(event);
                            }
                        }
                        Record::Collaboration { event } => {
                            let sequence = super::agents::number(&event, "sequence");
                            if self.collaboration_seen.insert(sequence) {
                                let event = self.archive.redactor.value(&event);
                                let follows = follows_call(&event, &document.messages);
                                running.push(event);
                                if !follows {
                                    resume_collaboration(
                                        &mut self.state,
                                        &mut running,
                                        turn_recorded,
                                    );
                                }
                            }
                        }
                    }
                }
                for (_, event) in waiting_processes {
                    self.state.process_receipt(event);
                }
                resume_collaboration(&mut self.state, &mut running, turn_recorded);
                self.state.close_tools();
                self.collaboration_observer = agent.collaboration();
                self.collaboration_records.clear();
                self.question_observer = agent.questions();
                self.question_observer.set_available(true);
                self.collaboration_cursor = self.collaboration_observer.events_since(0).0;
                self.state.collaboration = self
                    .collaboration_observer
                    .snapshot()
                    .into_iter()
                    .map(|record| self.archive.redactor.value(&record))
                    .collect();
                self.collaboration_return_pending = agent.has_open_collaboration_report();
                // Saved records do not contain execution timings, except the
                // time a process row carries in its own event.
                if turn_recorded {
                    self.state.finish_tool_turn();
                }
                for item in &mut self.state.items {
                    if let Item::Tool {
                        id, presentation, ..
                    } = item
                    {
                        presentation.started = None;
                        if !id.starts_with("process:") {
                            presentation.elapsed = None;
                        }
                    }
                }
                let cursor = document.input.draft.cursor;
                self.state.editor.set(document.input.draft.prompt());
                self.state.editor.cursor = cursor;
                super::recovery::carry_draft(&mut self.state.editor, carried);
                self.state.history.restore(document.input.history);
                self.state.suggestions.refresh(&self.state.editor.text);
                let pending_question = agent.has_pending_question();
                self.restore_staged();
                self.refresh_question();
                self.refresh_goal();
                self.refresh_todo();
                self.local_start(&format!("/resume {id}"));
                // The level and grants come back with the conversation (B12.6 T7).
                self.refresh_permission();
                let permissions = self.permission_summary();
                let reopened = self.state.goal.as_ref().is_some_and(|goal| {
                    goal.status == crate::goal::Status::Paused
                        && goal
                            .detail
                            .as_deref()
                            .is_some_and(|detail| detail.eq_ignore_ascii_case("session reopened"))
                });
                if reopened {
                    let notice = format!(
                        "Resumed {title} · Goal paused · /goal resume continues · {status} · {permissions}"
                    );
                    self.local_finish_quiet(Kind::Notice, &notice, vec![]);
                    self.goal_notice(Kind::Notice, notice);
                } else {
                    self.local_finish(
                        Kind::Notice,
                        &format!("Resumed {title} · {status} · {permissions}"),
                        vec![],
                    );
                }
                self.refresh_context();
                if pending_question {
                    self.state.begin_tool_turn();
                    self.state.activity = Some(super::activity::Activity::new());
                    let worker = super::Worker::continue_question(self.hold());
                    self.run_worker(worker);
                }
                self.state.changed();
                Ok(())
            }
            Err(error) => {
                super::recovery::carry_draft(&mut self.state.editor, carried);
                self.edited();
                self.state.selector = None;
                Err(self.archive.redactor.text(&error))
            }
        }
    }
}

/// Places resumed events as they were placed live.
fn resume_collaboration(
    state: &mut super::state::State,
    running: &mut Vec<crate::json::Value>,
    turn_recorded: bool,
) {
    for event in running.drain(..) {
        state.resumed_collaboration(event, turn_recorded);
    }
}

/// An event recorded by no agent call while a call ran: live it followed
/// that call's row, whose result is the next message.
fn follows_call(event: &crate::json::Value, messages: &[crate::json::Value]) -> bool {
    use crate::json::Value;
    event.get("in_call") == Some(&Value::Bool(true))
        && event.get("work").is_none()
        && event
            .get("after_message")
            .and_then(Value::as_usize)
            .and_then(|after| messages.get(after))
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            == Some("tool")
}
