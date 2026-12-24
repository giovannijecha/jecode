# Inspect and Full

Choose **Inspect** to understand a project without giving the model tools to
edit files or run commands. Choose **Full** only when you trust the work to run
as your operating-system user, even outside the project. Neither mode is offline.

## Choose a mode

Initial setup requires a choice. The TUI shows the current mode on the lower
border of the composer. Only you can change it. If a task needs more access, the
model cannot switch modes or obtain an exception.

| Scope | How to choose |
| --- | --- |
| Current conversation | Use `/mode` in the TUI or plain chat, or set it directly with `/mode inspect` or `/mode full`. |
| Launch or resume | Pass `--mode inspect` or `--mode full`. This sets the conversation's mode, not the user default. |
| New conversations | Use `/settings` → **Default mode**, or `jecode settings set mode inspect` or `jecode settings set mode full`. Check with `jecode settings get mode`. |
| Configuration file | Set the top-level `mode` string in [config.json](../reference/CONFIGURATION.md#the-configuration-file) to `inspect` or `full`. |

Without an explicit override, a new conversation (including `/new`) uses your
saved default. Resume restores that conversation's own mode instead. **A missing
choice means Inspect**: this includes an older configuration without `mode` and
a saved conversation without `mode`, even if your current default is Full.
If the last session write was incomplete, Jecode recovers the last valid
checkpoint in Inspect. You can explicitly select Full again.

For example, review a service without running its code:

```sh
jecode -C ../service --mode inspect "Trace how requests reach the handler"
```

## Inspect

The root limits model-directed file access. Jecode still loads applicable
project instructions and Git ignore metadata, including inherited rules,
when building context and filtering file names.

Jecode limits the tools and actions offered to the model:

| Tool | Available in Inspect |
| --- | --- |
| `read`, `list`, `search` | Inspect files under the launch directory (the current directory or the one chosen with `-C`). A repository root above it or a sibling worktree does not extend that scope. |
| `web` | `fetch` and `download` with GET or HEAD and no request body; `crawl` with GET only. Jecode saves responses in its temporary storage. |
| `process` | `list` and `poll` only. The model cannot send input, resize, interrupt or stop a process. |
| `agent` | The main agent can delegate analysis in the same project and review reports. It cannot stop or close an active collaborator. Closing, including through `review`, requires an idle collaborator with no active processes. |
| `todo_list`, `ask_user` | Each agent can manage its own plan. Only the main agent can ask you questions. |
| `steps` | Each step has the same restrictions as a direct call. |

[Supported Jecode references](../reference/TOOL_REFERENCE.md#read) remain
available: `read` can open `history:`, `skill:`, `output:`, `tmp:` and authorized
`attachment:` references. `list` and `search` can walk the agent's own `tmp:`
area. `search` also accepts a shared temporary file or a saved `output:` stream.
Attaching an outside file shares the copy, not its containing directory.

There is no `write` or `edit`, even for `tmp:`, and no `bash`, `exec` or `browser`.
Inspect limits model calls, not your own actions or Jecode's storage of
conversations, tool results and attachments. Requests still go to the provider.
Even a GET can disclose data in a URL or trigger a change on a remote service.
[Project instructions](PROJECT_INSTRUCTIONS.md#which-files-apply) from enclosing
directories can still enter the conversation.

## Full

Full adds file changes, commands, browser control, other supported web requests
and process control. Collaborators edit the same project files as the main
agent. Commands run with your account's access. The launch directory is a
starting point, **not an isolation boundary**. Jecode does not prompt before
each action. Review untrusted projects before enabling Full and keep backups
of important files.
See [Security](../../SECURITY.md#boundaries).

## Switching during work

A change applies to subsequent calls. It does not undo work, cancel a tool
already running in Full or stop a process it started. The warning counts active
processes of the main agent and live collaborators. You can still use
[`/process`](INTERFACE.md#processes) yourself in Inspect to control the main
agent's processes. It does not list collaborators' processes.
The model cannot access [legacy launches](INTERFACE.md#legacy-launches)
through the `process` tool in either mode.

Earlier notes describe the mode at the time, not the current tool set. Data
already read, including results from Full, stays in the conversation and can
still reach the provider. Switching to Inspect does not redact that history.
