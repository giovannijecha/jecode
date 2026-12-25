# Tool activity

In the TUI, look for `↳` in the conversation. This is the Trace row. It shows
what the agent is doing, then summarizes what ran. For what each tool can do,
see [Tools](TOOLS.md).

## Read a Trace row

While a tool runs, the row shows the action and its target, such as a file or
command. Consecutive calls between messages share one row. A trailing `+N`
counts calls that didn't fit. The row gives priority to a nonzero exit, even
if the agent has already moved on to another call.

For example, `↳ bash cargo test · exit 1` means the command returned 1. It
doesn't mean the turn stopped. The agent can read the failure, fix the code
and run the tests again. A problem that needs your attention appears separately
as a [notice](INTERFACE.md#notices).

To inspect a change, ask the agent to show the diff
in its [answer](../reference/MARKDOWN.md). To see a command's output, open
[`/process`](INTERFACE.md#processes), choose the process and press Enter.
Tab switches between output and errors.

## Processes

A command can keep running after its tool call returns. If the root process
exits while descendants are still running, `root exit` describes the root only.
Check `/process` for the current state. When a background command finishes,
its outcome appears in the conversation. See [Processes](TOOLS.md#processes)
for platform limits and when the agent continues automatically.

## Collaborators

Use [`/agents`](COLLABORATION.md#watch-in-the-tui) to check open assignments
and read returned results. For task progress and notes, open
[`/todo`](QUESTIONS_AND_PLANS.md#plans).
