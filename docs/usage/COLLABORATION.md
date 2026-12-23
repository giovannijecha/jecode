# Collaborating agents

Collaborators work in parallel in the **same project** as the main agent.
Git is not required. You keep talking to the main agent, which assigns the
work, reviews the results and closes assignments. Use `/agents` to follow along.

The main agent can delegate when you ask or when the work splits into
independent parts. In **Full**, edits take effect immediately. Jecode does not
reserve files. Give each collaborator a distinct scope and coordinate changes
to shared files. For example, one collaborator can edit a module while another
updates its documentation. If both need to edit the same file, have them work
in sequence.

## How collaborators work

Each collaborator starts with its own conversation and the main agent's current
model, effort and routing. It receives its assignment and any context the main
agent supplies, plus the project's `AGENTS.md` instructions and your personal
skills. It does not receive the main conversation. Later model changes in the
main conversation do not affect collaborators that already exist.

Collaborators follow the conversation's [mode](MODES.md). They have every tool
available to the main agent except `agent`, `ask_user` and `goal`. Only the main
agent can delegate, ask you questions or manage the conversation Goal.
Collaborators send questions to the main agent. Each has its own processes,
browsers, temporary files and history. Within one conversation `tmp:` and
`output:` references still resolve between a main agent and its collaborators
(see [Tool reference](../reference/TOOL_REFERENCE.md#read)), and `tmp:<agent>:path` lets the
main agent name one collaborator's temporary file. Those reads never write.

Attachments are shared: the main agent can pass an `attachment:ID` in an
assignment, and files a collaborator imports are readable by the main agent.

In **Inspect**, the main agent can delegate analysis and review reports. It
cannot stop or close a queued or running collaborator or stop its processes. It can
close an idle assignment only when no processes are active, even when closing
as part of a review.

## Assignment lifecycle

1. **Create.** The main agent creates one or more assignments at a time, each
   with a title, instructions and optional context. The interface
   numbers them `AGENT 1`, `AGENT 2` and so on. At most eight collaborators of a
   conversation work at once; the others wait, showing `Waiting for a free
   slot`, and start in the order they were created. Stopping a waiting
   collaborator ends it before it starts.
2. **Update.** While a collaborator works, the main agent can send revised
   instructions or new context. The collaborator receives the new version at its
   next model request; a tool call already running finishes first. Reports say
   which version they answer.
3. **Return.** The collaborator reports what it did and what it checked. If the
   main agent is idle in the TUI, a return wakes it to examine the result,
   unless you have a message queued or explicitly stopped the main turn.
4. **Review.** Before accepting the work, the main agent reads the current
   files, checks the combined result and follows up on any gaps. It records
   an explicit assessment against the latest `report_version`. Recording a
   review neither runs checks nor changes the project.
5. **Close.** The main agent can set `close: true` on `review` to close the
   assignment after recording the review, or close it separately. Closing
   removes the collaborator from `/agents`. A closed collaborator cannot take
   more work; the main agent creates a new assignment instead.

### What the report tells the main agent

The model receives three kinds of evidence alongside the report:

- `reported_files` lists files the collaborator declares. To supply this
  optional list, the collaborator puts a JSON array on the last line of the
  report, for example `Reported files: ["src/foo.rs"]`.
- `recorded_edits` lists files for which Jecode recorded edits. A file can
  appear here even if the collaborator did not name it in the report.
- `executed_checks` pairs a short command preview with the outcome Jecode
  observed. A background start is not a pass. Refused calls remain in the tool
  history but do not count as executed checks.

`diff` shows **recorded edit history**, not necessarily the complete or current
state of the project. With `path`, it pages through recorded hunks in call
order, including multi-file edits. Command changes and later writes may be
absent, and an edit is omitted when a provider reused its call ID for other
files. A path with no recorded edit is refused. If the child history is
unavailable, the file list can still show recorded paths, but requesting their
hunks returns an error.

### Agent actions

Only the main agent can call the `agent` tool.

| Action | Fields | Behavior |
| --- | --- | --- |
| `create` | `tasks`: one or more items with `title`, `instructions` and optional `context` | Queues collaborators, starts up to eight turns at once and returns IDs such as `a1`. |
| `update` | `id` and `instructions` and/or `context` | Sends a new version; omitted fields keep their last values. Also starts follow-up work on a returned collaborator. Work not received during the active turn joins the end of the queue when that turn finishes. |
| `list` | — | Open assignments. |
| `inspect` | `id` | Activity, assignment versions and report evidence. |
| `wait` | optional `id`, `timeout_ms` (0–60,000) | Waits for the selected collaborator or, without `id`, all collaborators. Returns current records on timeout; stays cancellable. |
| `stop` | `id` | Requests cancellation. Inspect cannot stop active work. |
| `review` | `id`, `report_version`, `note`; optional `close` | Records the main agent's assessment of the latest report. Set `close: true` to close afterwards under the same rules as `close`. |
| `diff` | `id`; optional `path`, `offset`, `limit` | Lists files with recorded edits. Specify a path for edit history. Use the returned path and `next_offset` for subsequent pages. Pages default to 16,384 bytes, at most 65,536. |
| `close` | `id` | Releases the collaborator. Inspect requires an idle collaborator with no active processes. |

A `review` receipt sets `report.already_delivered` when the full report is
already in the conversation's visible context. Use `inspect` to fetch the full
report and its current review state.

Collaborator IDs are never reused within a conversation. The displayed number is
the lowest one not held by an open collaborator, so `AGENT 1` can appear again
after the first one is closed.

## Watch in the TUI

Collaboration events appear as rows in the conversation: `AGENTS` when
collaborators are created, then `AGENTS` cards with a separate display number,
such as `#1`, for sent and received assignments, returns, reviews, stops and
closures. Plain Work chapter member rows keep the `AGENT N` identity. Failures
show in red and uncertain outcomes in amber. Ctrl+O shows each event's full
receipt, including instructions, recorded edits with line counts, report and
review state. See [Tool activity](TOOL_ACTIVITY.md#collaborators).

While collaborators work or need review, the footer shows an `AGENTS` badge with
counts.

`/agents` opens a list of open assignments with their state: running time,
returned or failed work awaiting review, or an unknown outcome. Press Enter on
one to read its conversation, drawn like the main one but read-only: its
assignments, tool calls, messages and final report, with file edits shown as
diffs. The view follows new output; scroll up to pause and press Alt+End to
return to the bottom. Esc goes back to the list, then to your draft. While
`/agents` is open, Esc does not stop the main turn. Opening a result does not
mark it reviewed.

In `--plain`, `/agents` prints the list and `/agents NUMBER` prints one record.
Plain chat does not watch collaborators while waiting for your input, so a
returned collaborator does not wake the main agent there. In a single prompt,
the main agent should wait for and review delegated work before it finishes.

## Stop, close and recover

Leaving a conversation or quitting stops its running collaborators and waits
for them to end. Neither stopping nor closing an assignment undoes edits to
the project.

If Jecode stops unexpectedly, a collaborator that was running is marked
**unknown** on resume. It is not restarted or replayed; check its files and
evidence before deciding what to retry. When you resume a conversation with
returned but unreviewed work, the main agent continues the review. Closed
assignments stay in history and do not trigger any model request.

Deleting a parent conversation keeps collaborator histories, files and a
recovery record. The deletion result says where. If an older version left
private project copies in your session storage, Jecode neither manages nor
removes them.

Collaborator data lives with the conversation, under
`~/.jecode/sessions/<project>/<session>/collaboration/`. Each collaborator's own
history, command output and temporary files are kept in its session folder
there, in the same layout as a main conversation. Collaborator histories cannot
be opened from `/resume`.
