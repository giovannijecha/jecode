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
        "Coordinate collaborators with separate contexts in this same project. Delegate only when asked or for substantial independent work. Give each a distinct scope; edits take effect immediately. Prefer one wait over repeated inspect. Returns arrive asynchronously. reported_files are claims; diff covers recorded_edits only, not commands or later writes. Check current files and executed_checks. Only the main agent can delegate and review. For a returned or failed report use review with id, report_version and note; add close:true when finished or update for follow-up and close later. Calls serialize with other tools.",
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
                        Value::string(
                            "Assignments for create; supply focused context rather than duplicating the entire conversation.",
                        ),
                    ),
                ]),
            ),
            (
                "id",
                string(
                    "Stable collaborator id from create/list. Required except for create/list and optional for wait.",
                ),
            ),
            (
                "instructions",
                string(
                    "Revised assignment for update; omit to keep the latest assignment when only sending context. Supply instructions, context, or both. Updates a running agent or starts follow-up work in its existing conversation.",
                ),
            ),
            (
                "context",
                string(
                    "Relevant context for update; omit to keep the latest context. Can be sent without instructions.",
                ),
            ),
            ("work", super::work()),
            (
                "timeout_ms",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(0)),
                    ("maximum", Value::number(60000)),
                    (
                        "description",
                        Value::string(
                            "Maximum wait time; returns sooner when the selected collaborator (or all collaborators without id) finishes.",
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
                            "Exact report.version of the latest returned assignment checked by the main agent; required for review.",
                        ),
                    ),
                ]),
            ),
            (
                "note",
                string("Main agent's assessment of the checked report, required for review."),
            ),
            (
                "close",
                Value::object([
                    ("type", Value::string("boolean")),
                    (
                        "description",
                        Value::string(
                            "For review only: release the collaborator after recording the assessment.",
                        ),
                    ),
                ]),
            ),
            (
                "path",
                string(
                    "For diff: a path in its files list. Pages recorded edit history, not the current file.",
                ),
            ),
            (
                "offset",
                Value::object([
                    ("type", Value::string("integer")),
                    ("minimum", Value::number(0)),
                    (
                        "description",
                        Value::string(
                            "Byte offset for paged diff content; use the next offset returned by the tool.",
                        ),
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
                        Value::string("Maximum bytes of paged diff content; default 16384."),
                    ),
                ]),
            ),
        ]),
        &["action"],
    )
}
