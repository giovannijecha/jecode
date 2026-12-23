# Questions and plans

The agent can ask for a decision, share its work plan, and work toward a
[Goal](#goals) you set. These are separate: an answer settles a question, a plan
shows the steps, and a Goal names the result to reach.

## Answer questions

When the agent asks, the questions replace the composer under a
`Waiting for you` marker, and an open menu or panel closes so they show at once.
One request holds one or more questions, answered one at a time and sent
together; answered titles other than the current one show `◉`, and when their
titles do not fit the step row, earlier ones give way to
`…` so the current one stays in view. A question can offer any number of
options, single or multiple choice, and then ends with **Other**, where you type your own answer; a question without
options takes typed text only. Nothing is preselected; an option marked as
recommended is only a suggestion.

Both single and multiple choice show `○` for an unselected option and `◉` for
a selected one. The `›` marker and highlighted row show only the cursor.

| Key | Action |
| --- | --- |
| Up/Down | Move between options without choosing. |
| `1`–`N` | Choose an option directly when nothing is focused; the last number focuses **Other**. Digits reach the first nine rows; Up/Down reach the rest. |
| Space | Select the highlighted option; for multiple choice, toggle it. |
| Typing | Fill **Other**; Ctrl+J adds a line. |
| Enter | Choose the highlighted option for single choice, or keep the toggled set for multiple choice; then move on, or send all answers on the last question. |
| Tab, Shift+Tab, Left/Right | Switch questions (Left/Right only outside typed text). |
| Esc | Return to the main conversation, leaving the questions pending. `/ask` reopens them. |
| Ctrl+D | Dismiss the questions; the agent learns that you gave no answer. |
| Ctrl+C | Stop the turn. |

If the questions arrive while you are typing a draft, nothing is focused and
Enter does nothing; your keys keep editing the draft until you pause or press
an arrow key or Tab. Answers in progress and your draft keep separate text.
While the main agent waits, collaborators and background processes keep
working, and `/agents` and `/todo` remain available.

After you answer, the conversation shows one `ASK USER` row with your answers.
Pending questions and answers in progress survive `/resume`; tool calls the
agent had planned after the question are recorded as not executed rather than
replayed.

In `--plain`, questions are asked one by one: type an option's number, a list
such as `1,3` for multiple choice, or your own words; `/dismiss` skips. Each
answer is saved before the next question. Single prompts and pipes cannot ask,
and collaborators never ask you directly.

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

## Goals

Set a result you can verify, for example `/goal Fix the CSV importer and make
its regression tests pass`. Jecode saves one Goal in the conversation and
starts work. You can also explicitly tell the model to start a Goal in a normal
message. A normal task without that request does not start one.

| Command | What it does |
| --- | --- |
| `/goal` | Read the objective, state and latest report. It does not call the model. |
| `/goal <text>` | Start the first Goal. If one already exists, compare the current text and the proposed text before replacing it. |
| `/goal pause` | Stop work and pause an active Goal. Esc or Ctrl+C also pauses it when they interrupt a turn. |
| `/goal resume` | Start work on a paused or blocked Goal. A completed Goal needs a new objective. |
| `/goal clear` | Remove the Goal and stop its automatic continuations without deleting the conversation or interrupting the current turn. |

To use `pause`, `resume` or `clear` as the objective itself, put `--` first:
`/goal -- pause`.

While the Goal is active, you can still send messages; they reach the agent
before another automatic turn. Questions work as usual. The current [mode](MODES.md)
still limits the tools available during automatic turns.
The model may pause or ask to replace the objective, but only you can confirm a
replacement, resume, or clear it. A model proposal waits for your decision in
the same turn. Closing it keeps the current text. Confirming a replacement on a
paused, blocked or completed Goal saves the new objective as paused.

When a turn ends, the model can request another turn, report what it verified,
or explain why it is blocked. Jecode does not run a separate evaluator. Without
a decision to continue, it does not start a new Goal turn. `Done` is the outcome
of a turn; `Goal complete` is the outcome reported for the objective.

The Goal survives context compaction and stays attached to its own conversation.
Reopening an active Goal leaves it paused. A regular message does not resume a
paused Goal, and `/new` starts with none. No Goal work runs after Jecode closes.
See [the CLI](CLI.md) for running or resuming a Goal from a shell.

## Plans

The plan belongs to the model; to change it, ask in the conversation. When the
model creates a plan, the conversation shows one `TODO` row with its title and
task count. Later updates add no rows.

`/todo` opens the current plan in place of the composer and updates live: the title,
a progress bar, `N of M done`, and each task with its number, owner and state
(`done`, `in progress`, `waiting`, `awaiting review`, `failed` or `cancelled`; a
task not started shows no state). A task shows `◉` once done and `○`
otherwise, colored by its state. Arrow keys scroll; Esc closes. It makes no
model request. In `--plain`, `/todo` prints the same information.

A task can name the collaborator working on it, shown as an `AGENTS` badge
followed by its display number, such as `#3`, outside the colored block.
When that collaborator returns, the task shows `awaiting review` (or `failed`)
until the main agent updates it; a collaborator's return never completes a task
by itself. Collaborators keep their own plans.

The plan survives resume, compaction and model changes, and is included in
exports. `/new` starts without one. It records the model's account of progress;
Jecode does not enforce it.

### Plan format

`{"action": "get"}` returns the current plan (revision 0 with no tasks if none
exists). `set` replaces the whole plan:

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

Statuses are `pending`, `in_progress`, `waiting`, `done` and `cancelled`. `note`
(visible only to the model) and `agent` (a collaborator such as `a1`) are
optional. A plan holds any number of tasks; `/todo` scrolls, and its rule shows
only `N of M done` when one cell per task would be too wide. Each request
carries a short view of the plan, and `get` returns all of it. Each successful
update returns the full
plan with a new revision number; an invalid update leaves the previous plan
unchanged. A `set` after every task is done or cancelled starts a new plan.
