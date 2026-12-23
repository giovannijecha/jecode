use crate::json::Value;

fn string(description: &str) -> Value {
    Value::object([
        ("type", Value::string("string")),
        ("description", Value::string(description)),
    ])
}

fn object(properties: Value, required: &[&str]) -> Value {
    Value::object([
        ("type", Value::string("object")),
        ("properties", properties),
        (
            "required",
            Value::Array(required.iter().map(|name| Value::string(*name)).collect()),
        ),
        ("additionalProperties", Value::Bool(false)),
    ])
}

pub(super) fn steps(tools: &[Value]) -> Value {
    let names = tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .filter(|name| !matches!(*name, "steps" | "ask_user" | "goal"))
        .map(Value::string)
        .collect();
    let step = object(
        Value::object([
            (
                "tool",
                Value::object([
                    ("type", Value::string("string")),
                    ("enum", Value::Array(names)),
                ]),
            ),
            (
                "arguments",
                Value::object([
                    ("type", Value::string("object")),
                    (
                        "description",
                        Value::string("The same arguments as that tool alone"),
                    ),
                ]),
            ),
        ]),
        &["tool", "arguments"],
    );
    Value::object([
        ("name", Value::string("steps")),
        (
            "description",
            Value::string(concat!(
                "Run several tools in order with one call, whenever you can already write the next calls without seeing earlier results: ",
                "edit then bash to verify, several edits, todo_list then read, or read plus search. ",
                "Every separate call sends the whole conversation again, so prefer this over consecutive calls. ",
                "Each step uses the current mode and has its own card. Results return in order. ",
                "The first failed or refused step, including a command with a non-zero exit, stops the rest, which report not_run. ",
                "A command that yields from the default wait, or a wait the user moves to the background, also leaves the rest not_run. ",
                "The process keeps running and the wait itself is not an error. An explicit wait_ms, even 0, lets later independent steps run ",
                "if the command simply returns a running process ID. Check its outcome before dependent work. ",
                "ask_user, goal and steps cannot be steps; media files need a read of their own."
            )),
        ),
        (
            "parameters",
            object(
                Value::object([(
                    "steps",
                    Value::object([
                        ("type", Value::string("array")),
                        ("minItems", Value::number(1)),
                        ("items", step),
                    ]),
                )]),
                &["steps"],
            ),
        ),
    ])
}

pub(super) fn todo() -> Value {
    let status = Value::object([
        ("type", Value::string("string")),
        (
            "enum",
            Value::Array(
                ["pending", "in_progress", "waiting", "done", "cancelled"]
                    .map(Value::string)
                    .into(),
            ),
        ),
    ]);
    let task = object(
        Value::object([
            (
                "id",
                string(
                    "Stable task ID across revisions, such as t1. Do not reuse an ID for different work.",
                ),
            ),
            ("title", string("Short action title.")),
            ("status", status),
            (
                "note",
                string("Optional short context, outcome or reason for waiting/cancellation."),
            ),
            (
                "agent",
                string(
                    "Optional collaborator ID, such as a1, that works on this task. Its return shows the task as awaiting your review and its failure as failed until you mark the task; a returned report never completes it.",
                ),
            ),
        ]),
        &["id", "title", "status"],
    );
    super::tool(
        "todo_list",
        concat!(
            "Own the current conversation's plan, which the user reads in /todo. ",
            "Skip it when you can finish in a few calls. For longer work, put set and the next tool call ",
            "in the same steps call when that tool needs no result from set. A standalone set takes a model round trip. ",
            "Update when a task finishes or the plan changes. get reads it. ",
            "set atomically replaces the full task list and records a chronological snapshot. ",
            "Keep existing task IDs when changing title, status or note. Use cancelled for work removed by a decision. ",
            "Only the main agent marks its plan and decides when a task is done, after reviewing any collaborator's returned work. ",
            "Collaborators keep their own plans. Calls run in order even with parallel:true."
        ),
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(["get", "set"].map(Value::string).into()),
                    ),
                ]),
            ),
            ("title", string("Plan title; required for set.")),
            (
                "tasks",
                Value::object([
                    ("type", Value::string("array")),
                    ("items", task),
                    (
                        "description",
                        Value::string(
                            "Complete replacement list; required for set. An empty list clears the current tasks.",
                        ),
                    ),
                ]),
            ),
        ]),
        &["action"],
    )
}

pub(super) fn goal() -> Value {
    super::tool(
        "goal",
        "Manage the current conversation's verifiable outcome, distinct from todo_list. Use create with objective only when the user explicitly requests starting a goal and none exists. Use propose with objective and optional reason to ask the user to confirm a replacement; never infer confirmation. For an active goal, end a turn with continue and the concrete next step in reason, completed and the verification in reason, blocked and what is missing, or pause when asked to wait. Give any user-facing prose in the same response before this last call. A decision ends the turn; continue requests the next turn without user input. Do not request continue just to wait for input. Only the user can resume or clear. Call directly, not in steps.",
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(
                            [
                                "create",
                                "propose",
                                "continue",
                                "completed",
                                "blocked",
                                "pause",
                            ]
                            .map(Value::string)
                            .into(),
                        ),
                    ),
                ]),
            ),
            ("objective", super::string()),
            ("reason", super::string()),
        ]),
        &["action"],
    )
}

pub(super) fn ask_user() -> Value {
    let option = object(
        Value::object([
            ("id", string("Stable option ID in this question.")),
            ("label", string("Short choice label.")),
            (
                "description",
                string("Optional consequence or tradeoff of this choice."),
            ),
            (
                "recommended",
                Value::object([("type", Value::string("boolean"))]),
            ),
        ]),
        &["id", "label"],
    );
    let question = object(
        Value::object([
            ("id", string("Stable question ID in this call.")),
            ("title", string("Short title shown in the question steps.")),
            (
                "question",
                string("One question requiring the user's decision or missing information."),
            ),
            (
                "context",
                string("Optional concise context for the decision."),
            ),
            (
                "multiple",
                Value::object([
                    ("type", Value::string("boolean")),
                    (
                        "description",
                        Value::string("True when the user may choose several options."),
                    ),
                ]),
            ),
            (
                "options",
                Value::object([("type", Value::string("array")), ("items", option)]),
            ),
        ]),
        &["id", "title", "question"],
    );
    super::tool(
        "ask_user",
        "Ask the user one or more focused questions and wait for explicit answers; they are answered one at a time and sent together. Each question may offer single or multiple choice options, and the user can always answer in their own words. Nothing is preselected and a recommendation is not an answer. The result lists each question's chosen option IDs and typed text. If interactive input is unavailable or the questions are dismissed, report that no answer was supplied; do not infer consent. Collaborators cannot ask the user directly. Calls run in order even with parallel:true.",
        Value::object([(
            "questions",
            Value::object([
                ("type", Value::string("array")),
                ("items", question),
                ("minItems", Value::number(1)),
            ]),
        )]),
        &["questions"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_sequences_offer_only_tools_that_can_run_inside_them() {
        for delegation in [false, true] {
            let tools = super::super::definitions_for(delegation)
                .as_array()
                .unwrap();
            let steps = tools
                .iter()
                .find(|tool| tool.get("name").and_then(Value::as_str) == Some("steps"))
                .unwrap();
            let array = steps
                .get("parameters")
                .unwrap()
                .get("properties")
                .unwrap()
                .get("steps")
                .unwrap();
            assert!(
                array.get("maxItems").is_none(),
                "prepared sequences have no fixed length cap"
            );
            let names = array
                .get("items")
                .unwrap()
                .get("properties")
                .unwrap()
                .get("tool")
                .unwrap()
                .get("enum")
                .and_then(Value::as_array)
                .expect("the model needs the supported step names");
            assert!(!names.contains(&Value::string("ask_user")));
            assert!(!names.contains(&Value::string("goal")));
            assert!(!names.contains(&Value::string("steps")));
            assert_eq!(names.contains(&Value::string("agent")), delegation);
            assert!(names.contains(&Value::string("todo_list")));
            assert!(names.contains(&Value::string("write")));
        }
    }

    #[test]
    fn work_tool_schemas_and_child_catalog_have_the_expected_contracts() {
        let todo = todo();
        let ask = ask_user();
        assert_eq!(todo.get("name").and_then(Value::as_str), Some("todo_list"));
        assert_eq!(ask.get("name").and_then(Value::as_str), Some("ask_user"));
        assert!(
            todo.get("description")
                .and_then(Value::as_str)
                .unwrap()
                .contains("the same steps call")
        );
        let todo_params = todo.get("parameters").unwrap();
        assert_eq!(
            todo_params
                .get("required")
                .and_then(Value::as_array)
                .unwrap(),
            &[Value::string("action")]
        );
        let ask_params = ask.get("parameters").unwrap();
        assert_eq!(
            ask_params
                .get("required")
                .and_then(Value::as_array)
                .unwrap(),
            &[Value::string("questions")]
        );
        let questions = ask_params
            .get("properties")
            .and_then(|properties| properties.get("questions"))
            .unwrap();
        assert!(questions.get("maxItems").is_none());
        assert_eq!(
            questions
                .get("items")
                .and_then(|item| item.get("required"))
                .map(Value::encode),
            Some(r#"["id","title","question"]"#.into())
        );
        let names = |delegation| {
            crate::tools::definitions_for(delegation)
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
        };
        assert!(names(true).contains(&"ask_user"));
        assert!(!names(false).contains(&"ask_user"));
        assert!(names(true).contains(&"goal"));
        assert!(!names(false).contains(&"goal"));
        assert!(names(false).contains(&"todo_list"));
    }
}
