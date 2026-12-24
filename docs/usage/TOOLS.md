# Tools

The conversation's [mode](MODES.md) determines which tools and actions the
model can use. Jecode checks each call and returns its result to the model.
See the [Tool reference](../reference/TOOL_REFERENCE.md) for exact arguments
and limits.

## How tool calls run

- A call runs only after the model's complete response has arrived; a partial or
  interrupted response never executes anything. Text that describes a change is
  not a change: only a tool call acts.
- An error, such as a missing file or a failed command, returns to the model as
  that call's result, so it can correct itself.
- Up to four adjacent read-only calls, such as reads, listings and searches, run
  at the same time. The model can also mark other adjacent calls as independent
  to run them in parallel, at most four at once. Results always enter the
  conversation in the original call order.
- The model can send several tools as one [`steps`](../reference/TOOL_REFERENCE.md#steps)
  call when it knows the arguments in advance, such as an edit followed by
  tests in Full. Each step has its own mode check and card. Independent calls
  can also share one model response without using `steps`.
- Jecode sets no limit on turn length, model requests or tool calls. A turn ends
  when the model answers without calling a tool, when you stop it, or on an
  error that needs you. See [Long-running work](LONG_WORK.md).

## Available tools

The main agent has 14 tools in Full when `browser` is available, 13 without it.
[Inspect](MODES.md#inspect) offers 9 tools: it omits `write`, `edit`, `bash`,
`exec` and `browser` and limits the actions for `agent`, `web` and `process`.

| Tool | What it does |
| --- | --- |
| `read` | Read a page of text, show an image or PDF, or consult saved command output, conversation history, skills and attachments. |
| `write` | Create or replace a whole text file. |
| `edit` | Apply exact text replacements to one file, or to any number of files in one call. Each file changes all or nothing; with several files, one that fails does not stop or undo the others. |
| `list` | List files and directories, optionally recursively and filtered by a pattern. |
| `search` | Find literal text in project files, with line numbers and context. |
| `bash` | Run commands in Jecode's own [command language](../reference/SHELL.md). |
| `exec` | Run a program directly with exact arguments, optionally in an interactive terminal. |
| `process` | Check, control or stop commands left running in the background. |
| `web` | Fetch, download or crawl web pages over HTTP(S). |
| `browser` | Control an installed Chrome or Edge browser. |
| `agent` | Delegate work to [collaborators](COLLABORATION.md). Main agent only. |
| `ask_user` | Ask you one or more [questions](QUESTIONS_AND_PLANS.md) and wait for answers. Main agent only. |
| `todo_list` | Keep a [plan](QUESTIONS_AND_PLANS.md#plans) for the conversation. |
| `steps` | Run several of these tools in order with [one call](../reference/TOOL_REFERENCE.md#steps). |

Within each mode, collaborators get the same tools except `agent` and
`ask_user`. They work in the same project as the main agent. In Inspect, the
main agent can delegate analysis and review reports, but cannot stop or close
active collaborators or stop their processes. It can close idle assignments
only when they have no active processes.

## Files

In Inspect, local file reads, listings and searches stay under the launch
directory. Jecode references and authorized attachments are also readable.
Each `read` takes one path. The model can request independent reads together,
choosing a different range for each. Each result carries its own status.
Access to a sibling worktree outside the launch directory requires Full.

Only Full offers `write` and `edit`, even for `tmp:`. `write` creates missing
parent directories. Writes and edits replace the file through a temporary
copy, so a failed edit leaves the original intact. Text is UTF-8.

`edit` applies its replacements in order to the result of the previous ones.
Each one must match exactly once, including whitespace and line endings; a
missing or ambiguous match leaves that file unchanged, and in a multi-file call the
other files are still written.

When `read` opens an image or PDF in the project or the temporary area, Jecode
stores a copy and shows it to the model on the next request, as it does for
[attachments](ATTACHMENTS.md#what-the-model-receives).

## Finding things

`list` and `search` are Jecode's own implementation; they need no installed
search program. By default they skip hidden entries (names starting with `.`)
and anything ignored by the project's `.gitignore` files or the repository's
`info/exclude`. Your global Git excludes file is not read. Both can be asked to
include hidden or ignored entries. `search` matches literal text; for regular
expressions in Full the model can run a program through `bash` or `exec`.
Both tools also work on directories in the agent's own `tmp:` area. `search`
can also search a single temporary file or saved `output:` stream. Nearby hits
share a block of lines. To read from a match, pass the block's `path` and
the matching line's `byte_offset` to `read`.

Recursive `list` returns shallower entries first. Its `exclude` argument accepts
path globs such as `["node_modules", "dist/"]` and skips matching entries before
traversal; a trailing `/` matches only directories.

## Commands

Both command tools require Full and run as your operating-system user. Their
starting directory does not limit where they can read or write.

`bash` runs commands in Jecode's own command language, the same on every
platform. It is not GNU Bash and never starts an installed shell; see
[Command language](../reference/SHELL.md) for what it supports. `exec` runs one program with
exact arguments and no shell parsing. Both start in the working folder and
receive `JECODE_TMP` and `TMPDIR` pointing to the conversation's
[temporary area](TEMPORARY.md), and `TEMP` and `TMP` too, except on Windows
when its path is 260 characters or longer. Jecode removes registered provider
credential variables from their environment.

Commands have no timeout unless the model sets one. A command that ends within
its initial wait returns the exit code and a preview of stdout and stderr (16 KiB
per stream by default); the complete output is saved and the model can read all
of it.

### Processes

Every `bash` and `exec` process belongs to the conversation that started it.
This includes interactive terminals (`tty: true`), GUI applications, servers,
watchers and their supervised descendants. They can keep running between turns,
through model or mode changes and during compaction. Jecode stops them when you
use `/new`, successfully switch to another conversation, delete the conversation
or quit. Save any work in those applications first.

Use `/process` to find a process ID and `/process stop ID` to stop it yourself.
In Inspect, the model can only list and poll processes. Only Full lets it send
input to an interactive program, interrupt or stop it. See
[Terminal interface](INTERFACE.md#processes) for the controls and
[legacy launches](INTERFACE.md#legacy-launches) for applications started by
older versions.

By default, interactive `exec` returns a process ID immediately and other
commands wait up to 10 seconds. If still running, they return a process ID so the model
can continue with independent work. The wait is not a timeout.

For a GUI, server or watcher, the model can use
`wait_ms: 0` to return immediately, then check that the window opened, request a
page or look for the watcher's ready message. A live process or empty output
alone does not establish readiness. Builds, tests, generation and exports need
a final outcome before dependent work or a claim of success.

When a process ends, the model is told once at its next request, with the outcome
and references to the saved output, so it does not have to keep checking. An idle
conversation continues on its own when a process ends by itself. If you stopped
the turn or it failed, the outcome waits for your next message, and a process you
stopped yourself never starts a turn. Queued messages go first, and an open menu
or question holds the continuation until you close or answer it.
In the plain chat the conversation continues at the next line you enter, an empty
one included, because reading a line blocks; a failed turn holds it until your next
prompt. A single prompt (`jecode "..."` or piped input) ends with its answer, and
that stops its processes.

On Windows, the supervised boundary includes the command and all its descendants
in its Job Object. On Linux, stopping a command covers its private session;
[a descendant that starts a separate session](PLATFORMS.md) can escape it. When the
command's root exits while the boundary stays open, the result shows the root's exit
code and, on Windows, which programs remain. A poll ends early after a short settling
period. If no call reported the root exit, it is announced once after 500 ms, using
the same idle-continuation rules as final process outcomes. `/process` shows the root
outcome and remaining programs too. Managed programs still end with the boundary's
timeout, stop or conversation cleanup.

Resuming a conversation does not restart its commands. Saved completion rows
remain available, including in plain chat. The model can read saved output
through its `output:` references and recorded outcomes through `history:processes`
even when the original process ID is no longer live.

## Live process alerts

In the interactive TUI, ask for a filter when starting a command or while it
runs. For example: “Tell me when the running dev server prints ‘error’ or
‘failed’.” The model can attach a filter to the current process without
restarting it. A match is just a line of output, not proof of failure: even
`0 errors` contains `error`. Use a more specific phrase to reduce noise.

A `PROC` row shows the total matches and latest message. Ctrl+O expands the last
five messages, collapsing consecutive repeats without losing their count.
Matches are grouped for 500 ms from the first one. Consecutive batches from
the same process update one row. The full saved streams stay available in
`/process`. A normal exit or session switch saves the latest displayed group;
a crash may lose up to 30 seconds of revisions after the first snapshot.

In the process list or its log, press `m` to mute or unmute an existing filter.
Muted messages do not replay, and changing the filter does not undo a mute.
Ask the model to remove the filter entirely if you no longer want it. None
of these actions stops the process or advances the model's output cursors.

These alerts do not wake the model. The usual root and completion notices
are independent. Filters only live as long as their processes. Plain chat,
single prompts and interactive child terminals do not support live alerts.
See [the tool reference](../reference/TOOL_REFERENCE.md#process) for details.

## Web and browser

`web` makes native HTTP(S) requests. Use `fetch` for a page and `download` for
raw bytes. HTML previews favor the main content when identifiable. The saved
`text_path` still includes the rest of the extracted text, even when the preview
skips a menu. The raw response remains available beyond the 4 MiB extraction limit.

For example, ask: “Read the documentation under /docs/ and find where it
explains refresh tokens.” The model can use `crawl` with `path_prefix: "/docs/"`,
then search the returned `pages_path` with `pattern: "*.txt"`. This looks through
pages already saved in the temporary area without contacting the site again.
The manifest maps each file back to its source. Use `crawl_id` to continue
visiting queued pages, or start a fresh request to check for changes.

By default a crawl follows links on the starting origins, one level deep,
up to 20 pages per call. In Inspect, `fetch` and `download` accept only GET or
HEAD without a body. `crawl` always uses GET. Jecode provides no search engine;
in Full the model can browse to a search site with `browser`.

`browser` drives an installed browser through its local DevTools interface: it
can open pages, read their text and interactive elements, click, type, wait,
scroll, take screenshots, run JavaScript and read console and network logs.
A standalone screenshot shows the image to the model automatically. In a
`steps` batch, the model gets a reference and can use `read` separately to see
the saved image. The browser starts headless by default; the model can open a
visible window, for example for a sign-in you complete yourself.

For keyboard behavior, `type` sends a sequence of key events, including Enter
for newlines and Tab for tabs. `press` supports individual keys and shortcuts
such as `Ctrl+z`, `Meta+z` and `Shift+Tab`, with an optional modifier bitmask.
`fill` replaces an input value without exercising per-character key handlers.

- **Which browser.** Jecode looks for Google Chrome and Microsoft Edge in their
  standard locations and on `PATH` (on Linux: `google-chrome`, `chromium`,
  `chromium-browser` or `microsoft-edge` on `PATH`). Set `JECODE_BROWSER` to the
  executable's path to use another one. Only Chrome and Edge have been tested.
- **Profiles.** Without a profile name, each browser uses a temporary profile
  that is deleted with the conversation's temporary files. A named profile is
  kept under `~/.jecode/browser/profiles/` and retains cookies and signed-in
  sessions between conversations.

Pages, screenshots and logs the agent reads become part of the conversation and
are sent to your model provider.

## What you see

In the TUI, each call appears as a compact card: a badge with the tool name,
its target and a one-line result. Related routine calls group into a Work
chapter, file changes show a diff, and Ctrl+O expands everything from the latest
turn. See [Tool activity](TOOL_ACTIVITY.md).
