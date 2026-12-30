use super::{boolean, choices, integer, object, string, tool};
use crate::json::Value;

pub(super) fn definition() -> Value {
    let task = object(
        Value::object([
            ("title", string()),
            ("instructions", string()),
            ("context", string()),
        ]),
        &["title", "instructions"],
    );
    tool(
        "agent",
        concat!(
            "Delegate only on request or for substantial independent work. Separate contexts, shared project: assign distinct scopes; changes apply immediately. ",
            "create takes tasks ([{title, instructions, context?}]); omit id for create/list. wait (optional id, timeout_ms 0-60000) beats repeated inspect; inspect also reads closed reports. ",
            "update (id, instructions/context) sends follow-up. diff (id, optional path, offset, limit 1-65536 default 16384) reads recorded edit history. ",
            "Check current files and executed_checks: reported_files are claims, diff shows recorded edits only. review (id, report_version, note, optional close:true) records your assessment; stop or close by id.",
        ),
        Value::object([
            (
                "action",
                choices(&[
                    "create", "update", "list", "inspect", "wait", "stop", "review", "diff",
                    "close",
                ]),
            ),
            (
                "tasks",
                Value::object([
                    ("type", Value::string("array")),
                    ("minItems", Value::number(1)),
                    ("items", task),
                ]),
            ),
            ("id", string()),
            ("instructions", string()),
            ("context", string()),
            ("timeout_ms", integer(0, Some(60000))),
            ("report_version", integer(1, None)),
            ("note", string()),
            ("close", boolean()),
            ("path", string()),
            ("offset", integer(0, None)),
            ("limit", integer(1, Some(65536))),
        ]),
        &["action"],
    )
}
