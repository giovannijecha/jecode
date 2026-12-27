# Questions and plans

Answer the agent's questions in the conversation. Use `/todo` to follow its plan.

## Answer questions

Reply in the composer as you would to any other message. There is no separate
question panel or response format. A single-prompt run ends with the agent's
reply; use a follow-up in the conversation to answer a question.

## Plans

The plan belongs to the model; to change it, ask in the conversation.
`/todo` shows only the current plan and updates live without making a model
request. The count shows completed tasks out of all non-cancelled tasks.
Type to filter and move with Up/Down. Press Enter to show a note directly
below its task. Use Page Up and Page Down to read a long note before moving
to another task. Enter or Esc folds a note you opened. Esc from the list
closes the plan.

`waiting` means the agent expects a result, for example from a test run in
progress. `blocked` means work cannot proceed without a change, for example
because a test file is missing. Selecting a blocked task shows its note
automatically.

A task can name the collaborator working on it.
For a pending or in-progress task, a collaborator's return shows as
`awaiting review` (or `failed`). Only the main agent marks the task done after
review. Collaborators keep their own plans.

The plan survives resume, compaction and model changes, and is included in
exports. `/new` starts without one. A plan records progress. Creating, updating
or reopening it never starts work or schedules another turn. In the TUI, a
[process finishing](TOOLS.md#processes) or a
[collaborator returning](COLLABORATION.md#assignment-lifecycle) can still
wake the agent independently of the plan.

### Plan format

The model uses `todo_list` to read and change the plan. Each request carries a
short view. `{"action": "get"}` returns the full plan without changing its
revision (revision 0 with no tasks if none exists).

Use `set` to replace the whole plan. Supply the plan title and the complete
ordered list of tasks, each with a unique, stable `id`, a `title` and a `status`.
IDs use ASCII letters, digits, `-` or `_`. Keep the same ID for the same task.
An empty `tasks` array clears the list. A `set` after every task is done or
cancelled starts a new plan.

```json
{
  "action": "set",
  "title": "Add the export",
  "tasks": [
    {"id": "inspect", "title": "Inspect the existing format", "status": "done"},
    {"id": "implement", "title": "Implement the exporter", "status": "in_progress"},
    {"id": "verify", "title": "Verify the exported file", "status": "pending", "note": "Check an empty input too"}
  ]
}
```

Valid task statuses are `pending`, `in_progress`, `waiting`, `blocked`, `done` and
`cancelled`. A task may also have an `agent` (a collaborator ID such as `a1`)
and a `note`. For `blocked`, always explain the obstacle in `note`.

Use `update` to change one or more existing tasks in place. List each `id`
once with at least one field to change: `title`, `status`, `note` or `agent`.
Omitted fields keep their values. An empty string clears `note` or `agent`.
To rename the plan or add, remove or reorder tasks, use `set` instead.

For example, after the `set` above, this marks implementation done and records
why verification cannot start, keeping both task titles:

```json
{
  "action": "update",
  "tasks": [
    {"id": "implement", "status": "done"},
    {"id": "verify", "status": "blocked", "note": "The sample CSV file is missing"}
  ]
}
```

Once the file is available, a single-task update can clear the reason:

```json
{
  "action": "update",
  "tasks": [{"id": "verify", "status": "in_progress", "note": ""}]
}
```

Each successful `set` or `update` increments the revision once and returns a
complete snapshot. Earlier snapshots stay intact. Changes are atomic: if any
task is invalid or an `update` names an unknown ID, neither the plan nor its
revision changes.
