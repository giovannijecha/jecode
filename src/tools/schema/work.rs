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

pub(super) fn todo() -> Value {
    let status = Value::object([
        ("type", Value::string("string")),
        (
            "enum",
            Value::Array(
                [
                    "pending",
                    "in_progress",
                    "waiting",
                    "blocked",
                    "done",
                    "cancelled",
                ]
                .map(Value::string)
                .into(),
            ),
        ),
    ]);
    let task = object(
        Value::object([
            (
                "id",
                string("Stable task ID, e.g. t1; never reuse for different work."),
            ),
            (
                "title",
                string("Short action. Required for set, like status."),
            ),
            ("status", status),
            (
                "note",
                string("Brief outcome or reason. Required when blocked."),
            ),
            (
                "agent",
                string(
                    "Collaborator ID, e.g. a1. A return needs review; it never completes a task.",
                ),
            ),
        ]),
        &["id"],
    );
    super::tool(
        "todo_list",
        concat!(
            "Manage /todo for substantial work. get reads, set replaces, update patches by ID (omit unchanged fields; empty note or agent clears it). Changes are atomic and ordered. ",
            "Update on progress; blocked needs a note, cancelled removes work from scope. Each agent owns its plan; review delegated work before marking done.",
        ),
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(["get", "set", "update"].map(Value::string).into()),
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
                            "set: full list (empty clears). update: one or more task patches.",
                        ),
                    ),
                ]),
            ),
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
        concat!(
            "Send related questions together. The user answers one at a time; selected IDs and typed answers return together. Allow single or multiple choices and free text. No preselection; recommendations are not answers. ",
            "Any answer satisfies after_success, not just approval. Read the reply before acting on it. If unavailable or dismissed, report no answer; never infer consent. Only the main agent can ask.",
        ),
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
    fn work_tool_schemas_and_child_catalog_have_the_expected_contracts() {
        let todo = todo();
        let ask = ask_user();
        assert_eq!(todo.get("name").and_then(Value::as_str), Some("todo_list"));
        assert_eq!(ask.get("name").and_then(Value::as_str), Some("ask_user"));
        assert!(
            todo.get("description")
                .and_then(Value::as_str)
                .unwrap()
                .contains("Update on progress")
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
        assert!(!names(true).contains(&"goal"));
        assert!(!names(false).contains(&"goal"));
        assert!(names(false).contains(&"todo_list"));
    }
}
