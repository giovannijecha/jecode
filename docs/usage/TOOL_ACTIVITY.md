# Tool activity

In the TUI, tool calls between assistant replies collapse into a single quiet
centered rule: `─ tool use ─` for a single call, or `─ tool use · N ─` when
multiple consecutive calls ran in a burst. For what each tool can do, see
[Tools](TOOLS.md).

## Reading the conversation

While tools are executing, the live status row above the composer reports the
turn's phase (`Working`, `Thinking`, `Waiting for model`, `Writing` or
`Retrying…`) rather than per-call commands or arguments.

Individual call records, results and file changes remain intact in the session
archive for replay, export and model history. To inspect a change or command
output, ask the agent to show it in its [answer](../reference/MARKDOWN.md).

## Processes

A command can keep running after its tool call returns. The model inspects and
stops background jobs with `process`; switching conversations or exiting stops
them automatically. When a background command finishes, a quiet `tool use` row
marks the event in the conversation and the agent can continue with the result.
See [Processes](TOOLS.md#processes) for platform limits and when the agent
continues automatically.

## Collaborators

Collaborator creation, returns and failures join the same `tool use` dividers in
the conversation; see [Collaborating agents](COLLABORATION.md#in-the-tui).
