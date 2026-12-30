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
  at the same time. State-changing calls run in order. Results always enter the
  conversation in the original call order. See
  [Scheduling](../reference/TOOL_REFERENCE.md#scheduling).
- Jecode sets no limit on turn length, model requests or tool calls. A turn ends
  when the model answers without calling a tool, when you stop it, or on an
  error that needs you. See [Long-running work](LONG_WORK.md).

## Available tools

The main agent has 10 tools in Full when `browser` is available, 9 without it.
[Inspect](MODES.md#inspect) offers 6 tools: it omits `write`, `edit`, `execute`
and `browser` and limits the actions for `agent`, `web` and `process`.

| Tool | What it does |
| --- | --- |
| `read` | Read a page of text, show an image or PDF, or consult saved command output, conversation history, skills and attachments. |
| `write` | Create or replace a whole UTF-8 text file (`created`, `replaced` or `unchanged` and byte count). |
| `edit` | Apply ordered exact text replacements to one UTF-8 file, all or nothing. |
| `list` | List files and directories, optionally recursively and filtered by a pattern. |
| `search` | Find literal text in project files, with line numbers and optional context. |
| `execute` | Run one native executable directly with exact literal arguments and no command shell. |
| `process` | List, poll or stop commands left running in the background. |
| `web` | Fetch, download or crawl web pages over HTTP(S). |
| `browser` | Control an installed Chrome or Edge browser. |
| `agent` | Delegate work to [collaborators](COLLABORATION.md). Main agent only. |

Within each mode, collaborators get the same tools except `agent`. They work in the same project as the main agent. In Inspect, the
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

`edit` applies its ordered replacements to one file, each seeing the result of
the previous ones. Each `old_text` must match exactly once, including
whitespace and line endings; a missing or ambiguous match leaves the file
unchanged. To change several files, send separate `edit` calls in the same
response.

When `read` opens an image or PDF in the project or the temporary area, Jecode
stores a copy and shows it to the model on the next request, as it does for
[attachments](ATTACHMENTS.md#what-the-model-receives).

## Finding things

`list` and `search` are Jecode's own implementation; they need no installed
search program. By default they skip hidden entries (names starting with `.`)
and anything ignored by the project's `.gitignore` files or the repository's
`info/exclude`. Your global Git excludes file is not read. Both can be asked to
include hidden or ignored entries, and both accept `exclude` path globs such as
`["node_modules", "dist/"]` to prune matching entries before traversal (a
trailing `/` matches only directories). `search` matches literal text (in both
Inspect and Full), returns matching lines only by default (`context: 0`), and
centers long-line previews around the match within 1 KiB. Both tools also work
on directories in the agent's own `tmp:` area. `search` can also search a single
temporary file or saved `output:` stream. Nearby hits share a block of lines. To
read from a match, pass the block's `path`, the hit's `line` as `offset`, and
`match_byte_offset` as `byte_offset` to `read`.

Recursive `list` returns shallower entries first.

## Commands

`execute` requires Full and runs as your operating-system user. Its starting
directory does not limit where it can read or write.

`execute` starts one program directly with exact literal `args` and no shell
parsing, quoting or expansion. Standalone `tmp:` words in `executable`, `args`
and `cwd` resolve to the conversation's [temporary area](TEMPORARY.md). It
starts in the working folder by default, closes stdin immediately, supports
`cwd` and string `env` overrides, and exports `JECODE_TMP` and `TMPDIR`
pointing to the temporary area (plus `TEMP` and `TMP`, except on Windows when
its path is 260 characters or longer). Jecode removes registered provider
credential variables from the child environment.

Commands have no timeout. A command waits up to `wait_ms` (default 10 seconds)
and returns a unified process observation with `process_id`, `status`,
`root_exit_code` when known, and an 8 KiB bounded preview per stream (`stdout`
and `stderr`); the complete output is saved under `output:` references and the
model can read all of it.

### Processes

Every `execute` process belongs to the conversation that started it.
This includes GUI applications, servers, watchers and their supervised
descendants. They can keep running between turns, through model or mode changes
and during compaction. Jecode stops them when you use `/new`, successfully
switch to another conversation, delete the conversation or quit. Save any work
in those applications first.

In Inspect, the model can only `list` and `poll` processes. Only Full lets it
`stop` a process.

By default, `execute` waits up to 10 seconds. If the command is still running,
it returns `status: "running"` and a `process_id` so the model can continue
with independent work. The wait is not a timeout.

For a GUI, server or watcher, the model can use `wait_ms: 0` to return
immediately, then check that the window opened, request a page or look for the
watcher's ready message. A live process or empty output alone does not
establish readiness. Builds, tests, generation and exports need a final outcome
before dependent work or a claim of success.

When a process ends, the model is told once at its next request, with the outcome
and references to the saved output, so it does not have to keep checking. An idle
conversation continues on its own when a process ends by itself. If you stopped
the turn or it failed, the outcome waits for your next message, and a process you
stopped yourself never starts a turn. Queued messages go first, and an open
selector holds the continuation until you close it.
A single prompt (`jecode "..."` or piped input) ends with its answer, and
that stops its processes.

On Windows, the supervised boundary includes the command and all its descendants
in its Job Object. On Linux, stopping a command covers its private session,
not [a separate Linux session or a Windows process launched via WSL interop](PLATFORMS.md).
When the command's root exits while the boundary stays open, the result shows
`root_exit_code` while `status` remains `running`. A poll ends early after a
short settling period. If no call reported the root exit, it is announced once
after 500 ms, using the same idle-continuation rules as final process outcomes.
Managed programs still end on `process` `stop` or conversation cleanup.

Resuming a conversation does not restart its commands. Saved completion rows
remain available. The model can read saved output
through its `output:` references and recorded outcomes through `history:processes`
even when the original process ID is no longer live.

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
A screenshot shows the image to the model automatically. The model can use
`read` with its reference to see it again. The browser starts headless by default; the model can open a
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

In the TUI, consecutive calls between messages collapse into a quiet centered
`─ tool use ─` (or `─ tool use · N ─`) row. See [Tool activity](TOOL_ACTIVITY.md).
