use super::Agent;
use crate::backend::{CacheRetention, retention};
use crate::context::{Context, PROJECT_HEADER, SKILLS_HEADER, StateKind};
use crate::json::Value;
use crate::mode::Mode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const NO_INSTRUCTIONS: &str =
    "Project instructions from AGENTS.md: none apply now; earlier ones no longer apply.";
const NO_SKILLS: &str =
    "Personal skills: none are available now; earlier catalog entries no longer apply.";

/// Request instructions, collaborator reports and process news, read
/// before `messages` is locked.
pub(super) struct Environment {
    // One snapshot for the request's prompt, catalog, state and size estimate.
    // Tool execution still checks the live mode at dispatch.
    pub(super) mode: Mode,
    instructions: String,
    pub(super) reports: Vec<(String, String)>,
    pub(super) completions: Vec<crate::tools::processes::Completion>,
    pub(super) roots: Vec<crate::tools::processes::RootNotice>,
}

fn join<const N: usize>(parts: [String; N]) -> String {
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl Agent {
    pub(super) fn initial_system_message(&self, mode: Mode) -> Value {
        let browser = crate::browser::executable_available();
        let mut message = self.message_for_mode(mode, self.native_prompt(mode, browser));
        if !browser && let Value::Object(fields) = &mut message {
            fields.insert(crate::tools::NO_BROWSER.into(), Value::Bool(true));
        }
        message
    }

    #[cfg(test)]
    pub(super) fn system_message(&self) -> Value {
        let mode = self.modes.current();
        self.message_for_mode(mode, self.native_prompt(mode, true))
    }

    fn message_for_mode(&self, mode: Mode, prompt: &str) -> Value {
        let environment = Value::object([
            (
                "working_directory",
                Value::string(self.tools.root().to_string_lossy()),
            ),
            ("host_operating_system", Value::string(std::env::consts::OS)),
            ("command_shell", Value::string("Jecode shell")),
            (
                "file_tool_access",
                Value::string(if mode == Mode::Full {
                    "user_files_and_jecode_references"
                } else {
                    "project_directory_and_session_and_skill_references"
                }),
            ),
            (
                "bash_access",
                Value::string(if mode == Mode::Full {
                    "Full"
                } else {
                    "unavailable"
                }),
            ),
            ("tool_execution", Value::string("direct")),
            ("background_resume", Value::string(self.background_resume())),
            // Spares version-control probes in folders that have none.
            (
                "git_repository",
                Value::Bool(
                    self.tools
                        .root()
                        .ancestors()
                        .any(|folder| folder.join(".git").exists()),
                ),
            ),
        ]);
        Value::object([
            ("role", Value::string("system")),
            (
                "content",
                Value::string(format!(
                    "{}\n\nEnvironment:\n{}",
                    prompt,
                    environment.encode()
                )),
            ),
        ])
    }

    /// The native prompt and environment. Project instructions and the skill
    /// catalog change during a conversation, so they travel in an instruction
    /// snapshot instead and leave this request prefix unchanged.
    pub(super) fn current_system_message_for(&self, messages: &[Value], mode: Mode) -> Value {
        // The first message records whether the conversation began without
        // a browser; its prompt and tool catalog keep that choice.
        let browser = messages
            .first()
            .and_then(|system| system.get(crate::tools::NO_BROWSER))
            != Some(&Value::Bool(true));
        let prompt = self.native_prompt(mode, browser);
        let mut message = self.message_for_mode(mode, prompt);
        // The prompt opens every conversation's instructions; adapters with
        // explicit cache breakpoints keep it apart from the folder's part.
        if let Value::Object(fields) = &mut message {
            fields.insert("jecode_cache_prefix".into(), Value::number(prompt.len()));
            fields.insert(
                retention::MARKER.into(),
                Value::string(self.cache_retention().id()),
            );
            // Input belongs to this run, not the archived conversation.
            if !self.child && self.questions.can_ask() {
                fields.insert(crate::tools::schema::ASK_USER.into(), Value::Bool(true));
            }
            if mode == Mode::Inspect {
                fields.insert(crate::tools::schema::INSPECT.into(), Value::Bool(true));
            }
            if !browser {
                fields.insert(crate::tools::NO_BROWSER.into(), Value::Bool(true));
            }
        }
        message
    }

    #[cfg(test)]
    pub(super) fn current_system_message(&self) -> Value {
        self.current_system_message_for(&self.messages.lock().unwrap(), self.modes.current())
    }

    /// Keep a deterministic order when both sources change in one request.
    pub(super) fn pending_snapshots(&self, context: &Context) -> impl Iterator<Item = String> {
        let rules = &self.project_instructions;
        let project = context.pending_snapshot(StateKind::Project, !rules.is_empty(), || {
            let body = if rules.is_empty() {
                NO_INSTRUCTIONS.to_owned()
            } else {
                format!("Project instructions from AGENTS.md:\n\n{}", self.redact(rules))
            };
            format!("{PROJECT_HEADER} Replaces earlier project instructions only. Explicit user requests take precedence.\n\n{body}")
        });
        let catalog = self.skill_instructions();
        let skills = context.pending_snapshot(StateKind::Skills, !catalog.is_empty(), || {
            let body = if catalog.is_empty() {
                NO_SKILLS.to_owned()
            } else {
                self.redact(&catalog)
            };
            format!("{SKILLS_HEADER} Replaces earlier skill listings only.\n\n{body}")
        });
        project.into_iter().chain(skills)
    }

    /// A user preference read at every request, like auto-compact.
    pub fn set_cache_retention(&self, retention: CacheRetention) {
        self.cache_retention
            .store(retention == CacheRetention::Long, Ordering::Relaxed);
    }

    pub fn cache_retention(&self) -> CacheRetention {
        if self.cache_retention.load(Ordering::Relaxed) {
            CacheRetention::Long
        } else {
            CacheRetention::Short
        }
    }

    pub(crate) fn cache_retention_preference(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cache_retention)
    }

    #[cfg(test)]
    pub(super) fn request_environment(&self) -> String {
        let environment = self.environment();
        let messages = self.messages.lock().unwrap();
        self.request_environment_for(&environment, &messages, &self.context)
    }

    /// Reads the request instructions that do not depend on messages. Call it
    /// before locking `messages`: a collaborator receipt holds collaboration
    /// state while it appends to this conversation, so the lock order is
    /// collaboration state, then messages. One snapshot serves the instructions
    /// and the reports, so they describe the same moment.
    pub(super) fn environment(&self) -> Environment {
        let records = if self.child {
            Vec::new()
        } else {
            self.collaboration.snapshot()
        };
        let mut completions = Vec::new();
        let mut roots = Vec::new();
        for notice in self.tools.process_notices(&self.redactor) {
            match notice {
                crate::tools::processes::Notice::Root(root) => roots.push(root),
                crate::tools::processes::Notice::Finished(done) => completions.push(done),
            }
        }
        let mode = self.modes.current();
        let access = match mode {
            Mode::Inspect => {
                "Mode: Inspect. Read project files and Jecode references, consult web sources and analyze. No file edits, commands or browser control. Only the user can change /mode."
            }
            Mode::Full => {
                "Mode: Full. File and command tools run as the user, including outside this folder."
            }
        };
        Environment {
            mode,
            instructions: join([
                access.into(),
                self.temporary_instructions(),
                collaboration_instructions(&records),
            ]),
            reports: collaboration_reports(&records),
            completions,
            roots,
        }
    }

    pub(super) fn request_environment_for(
        &self,
        environment: &Environment,
        messages: &[Value],
        context: &crate::context::Context,
    ) -> String {
        join([
            environment.instructions.clone(),
            Self::todo_instructions(messages, context),
        ])
    }

    fn todo_instructions(messages: &[Value], context: &crate::context::Context) -> String {
        let Some(receipt) = crate::todo::latest_receipt(messages) else {
            return String::new();
        };
        let plan = receipt.plan;
        if receipt.call_index >= context.from
            && !context.returned.contains(&receipt.call_index)
            && !context.returned.contains(&receipt.result_index)
        {
            return format!(
                "Current conversation plan, revision {}. See the matching tool result or use todo_list action=get for the full plan.",
                plan.revision
            );
        }
        fn short(text: &str, chars: usize) -> String {
            match text.char_indices().nth(chars) {
                Some((end, _)) => format!("{}…", &text[..end]),
                None => text.to_owned(),
            }
        }
        // Once the receipt leaves the model window, surface obstacles and
        // current work first, even on a long plan. History keeps the full notes.
        let mut text = format!(
            "Current conversation plan, revision {}: {}. Use todo_list action=get for the full plan.",
            plan.revision,
            short(&plan.title, 240)
        );
        let mut tasks: Vec<_> = plan.tasks.iter().collect();
        tasks.sort_by_key(|task| match task.status.as_str() {
            "blocked" => 0,
            "in_progress" | "waiting" => 1,
            "pending" => 2,
            _ => 3,
        });
        for task in tasks {
            let mut row = format!(
                "\n{} [{}] {}",
                short(&task.id, 80),
                task.status,
                short(&task.title, 240)
            );
            if let Some(agent) = &task.agent {
                row.push_str(&format!(" ({})", short(agent, 60)));
            }
            if !task.note.is_empty() {
                row.push_str(&format!(" — {}", short(&task.note, 240)));
            }
            if text.len() + row.len() > 3950 {
                text.push_str("\nFurther tasks omitted.");
                break;
            }
            text.push_str(&row);
        }
        text
    }
}

fn collaboration_instructions(records: &[Value]) -> String {
    if records.is_empty() {
        return String::new();
    }
    let mut lines = vec![
        "Active collaborators in this session. Only you, the main agent, review their work. For each returned or failed report still awaiting review, inspect and verify the evidence, then call agent with action=review, id, report_version from the report, and a note recording your assessment. Inspection or a text summary does not record review. Use close:true on review when finished, or follow up and close separately. Check current files: reported_files are claims; recorded_edits can omit command changes.".to_owned(),
    ];
    for record in records {
        let field = |name| {
            record
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let id = field("id");
        let title = field("title");
        let state = field("state");
        let received = record
            .get("received_version")
            .and_then(Value::as_usize)
            .unwrap_or(0);
        let reviewed = record.get("reviewed") == Some(&Value::Bool(true));
        let report_version = record
            .get("report")
            .and_then(|report| report.get("version"))
            .and_then(Value::as_usize);
        let review_state = match (state.as_str(), reviewed) {
            ("returned" | "failed", false) => "awaiting main-agent review",
            ("returned" | "failed", true) => "reviewed; close when finished",
            ("running" | "stopping", _) => "working",
            _ => "close when safe to release",
        };
        // Only transitions change this line: state persists at the position
        // first sent, so progress text would grow every request. Reports
        // join once through `collaboration_reports`.
        lines.push(format!(
            "{id} {title}: {state}, received assignment v{received}, report {}, {}",
            report_version.map_or_else(|| "none".to_owned(), |version| format!("v{version}")),
            review_state
        ));
    }
    lines.join("\n")
}

/// Reports of active collaborators as `(marker, entry)`. Runtime state
/// carries each report once, where it arrived, rather than on every update.
fn collaboration_reports(records: &[Value]) -> Vec<(String, String)> {
    records.iter().filter_map(collaboration_report).collect()
}

pub(super) fn collaboration_report(record: &Value) -> Option<(String, String)> {
    let id = record.get("id").and_then(Value::as_str)?;
    let report = record.get("report")?;
    let version = report.get("version").and_then(Value::as_usize)?;
    let text = report.get("text").and_then(Value::as_str)?;
    let marker = format!("{id} report v{version}:");
    let entry = format!("{marker} {}", text.chars().take(2000).collect::<String>());
    Some((marker, entry))
}
