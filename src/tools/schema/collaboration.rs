use crate::json::Value;

pub(super) fn definition() -> Value {
    let string = |description: &str| {
        Value::object([
            ("type", Value::string("string")),
            ("description", Value::string(description)),
        ])
    };
    let task = Value::object([
        ("type", Value::string("object")),
        ("additionalProperties", Value::Bool(false)),
        (
            "required",
            Value::Array(["title", "instructions"].map(Value::string).into()),
        ),
        (
            "properties",
            Value::object([
                ("title", string("Short assignment title.")),
                (
                    "instructions",
                    string("Concrete objective, scope, expected deliverable and checks."),
                ),
                (
                    "context",
                    string(
                        "Relevant facts and source references for the collaborator's own context.",
                    ),
                ),
            ]),
        ),
    ]);
    super::tool(
        "agent",
        concat!(
            "Delegate only on request or for substantial independent work. Separate contexts, shared project: assign distinct scopes; changes apply immediately. Prefer wait to repeated inspect. Reports arrive asynchronously. ",
            "Check current files and executed_checks: reported_files are claims, diff shows recorded edits only. Review each returned or failed report. Use close:true on review when finished, or update for follow-up and close later.",
        ),
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(
                            [
                                "create", "update", "list", "inspect", "wait", "stop", "review",
                                "diff", "close",
                            ]
                            .map(Value::string)
                            .into(),
                        ),
                    ),
                ]),
            ),
            (
                "tasks",
                Value::object([
                    ("type", Value::string("array")),
                    ("minItems", Value::number(1)),
                    ("items", task),
                    (
                        "description",
                        Value::string("create: focused assignments, not the whole conversation."),
                    ),
                ]),
            ),
            (
                "id",
                string(
                    "Omit for create/list. Optional for wait; otherwise required. inspect also retrieves closed reports by id.",
                ),
            ),
            (
                "instructions",
                string(
                    "update: revised assignment or follow-up. Supply instructions, context or both; omitted fields stay unchanged.",
                ),
            ),
            (
                "context",
                string("update: relevant facts and source references."),
            ),
            (
                "timeout_ms",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(0)),
                    ("maximum", Value::number(60000)),
                    (
                        "description",
                        Value::string(
                            "Wait up to this many ms for one collaborator by id, or all if omitted.",
                        ),
                    ),
                ]),
            ),
            (
                "report_version",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(1)),
                    (
                        "description",
                        Value::string(
                            "review: required exact report.version of the latest checked report.",
                        ),
                    ),
                ]),
            ),
            (
                "note",
                string("review: required assessment of the checked report."),
            ),
            (
                "close",
                Value::object([
                    ("type", Value::string("boolean")),
                    (
                        "description",
                        Value::string("review only: release after recording the assessment."),
                    ),
                ]),
            ),
            (
                "path",
                string("diff: path from files. Recorded history, not current content."),
            ),
            (
                "offset",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(0)),
                    (
                        "description",
                        Value::string("diff: resume at the returned byte offset."),
                    ),
                ]),
            ),
            (
                "limit",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(1)),
                    ("maximum", Value::number(65536)),
                    (
                        "description",
                        Value::string("diff: byte limit, default 16384."),
                    ),
                ]),
            ),
        ]),
        &["action"],
    )
}
