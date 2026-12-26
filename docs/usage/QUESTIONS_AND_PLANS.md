# Questions and plans

Answer the agent's questions in the conversation. Use `/todo` to follow its plan.

## Answer questions

In the TUI, questions replace the composer and close any open menu or panel.
Answer one question at a time. Jecode sends the answers together only when
every question has an answer. You can type your own answer instead of choosing
an option. For multiple choice, you can combine text with your picks.

The highlight shows focus. A filled circle (`●`) marks a selection and `○` an
unselected option. Nothing is preselected, even if marked `recommended`.

| Key | Action |
| --- | --- |
| Up/Down | Move between options without choosing. |
| Space | Select the highlighted option; for multiple choice, toggle it. |
| Typing | Enter your own answer; Ctrl+J adds a line. |
| Enter | Choose the highlighted option for single choice, or keep the toggled set for multiple choice; then move on, or send all answers on the last question. |
| Tab, Shift+Tab, Left/Right | Switch questions (Left/Right only outside typed text). |
| Esc or Ctrl+C | Dismiss the whole request and return to your draft. The agent learns that you dismissed it, not that you agreed. No partial answers are sent. |

If the questions arrive while you are typing a draft, nothing is focused and
Enter does nothing; your keys keep editing the draft until you pause or press
an arrow key or Tab. Answers in progress and your draft keep separate text.
Collaborators and background processes keep working while you answer.

After you send, each answer appears under its question in the conversation.
Pending questions and answers in progress survive `/resume`; tool calls the
agent had planned after the question are recorded as not executed rather than
replayed.

In `--plain`, questions are asked one by one: type an option's number, a list
such as `1,3` for multiple choice, or your own words; `/dismiss` skips. Each
answer is saved before the next question. Single prompts and pipes cannot ask,
and collaborators never ask you directly.

After plain chat starts reading ahead for a process or collaborator, a question
can show `Reply with PREFIX <reply>`. Include the displayed prefix and a
space before the first reply, including `/dismiss`. Other lines are queued for
chat, not treated as answers. If input closes before you answer, the question
and queued text are saved for resume; the text is not sent automatically.

### Question format

```json
{
  "questions": [
    {
      "id": "format",
      "title": "Format",
      "question": "Which format should the export use?",
      "context": "The current exporter produces one file.",
      "options": [
        {"id": "csv", "label": "CSV", "description": "Open in a spreadsheet", "recommended": true},
        {"id": "json", "label": "JSON", "description": "Keep nested fields"}
      ]
    },
    {
      "id": "fields",
      "title": "Fields",
      "question": "Which fields should be included?",
      "multiple": true,
      "options": [
        {"id": "dates", "label": "Dates"},
        {"id": "owners", "label": "Owners"}
      ]
    }
  ]
}
```

The result tells the model whether you answered, dismissed, stopped the turn or
could not be asked. An answer lists, for each question ID, the chosen option IDs
and any text you typed.

## Plans

The plan belongs to the model; to change it, ask in the conversation.
`/todo` shows only the current plan and updates live without making a model
request. The count shows completed tasks out of all non-cancelled tasks.
Type to filter and move with Up/Down. Press Enter to show a note directly
below its task. Use Page Up and Page Down to read a long note before moving
to another task. Enter or Esc folds a note you opened. Esc from the list
closes the plan.
In `--plain`, `/todo` prints the plan instead.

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
