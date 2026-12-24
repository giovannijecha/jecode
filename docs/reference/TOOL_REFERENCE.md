# Tool reference

Exact arguments, defaults and limits of the tools Jecode gives the model. For an
overview, read [Tools](../usage/TOOLS.md) first. The model receives these
contracts in the prompt and tool schemas. Use this page to interpret results,
diagnose behavior and write [skills](../usage/SKILLS.md).

This reference covers the full catalog. [Inspect](../usage/MODES.md#inspect)
limits tools and actions, including inside `steps`. Collaborators use the same
mode but never have `agent` or `ask_user`.

## Arguments

Every tool except `steps` accepts an optional boolean `parallel`. The routine tools `read`,
`list`, `search`, `bash`, `exec`, `process`, `web` and `browser` also
accept two display-only strings: `work`, a short label that groups related calls
into a [Work chapter](../usage/TOOL_ACTIVITY.md#work-chapters), and
`description`, a caption for the call's card. `agent` accepts `work` too.
Neither changes what the call does.

| Tool | Required | Optional |
| --- | --- | --- |
| `read` | `path` or `paths` | `offset`, `limit`, `byte_offset` (with `path` only), `encoding` (single `output:` path only) |
| `write` | `path`, `content` | — |
| `edit` | `path` and `edits`, or `files` | — |
| `list` | — | `path`, `recursive`, `pattern`, `exclude`, `include_hidden`, `include_ignored`, `offset`, `limit` |
| `search` | `query` | `path`, `pattern`, `case_sensitive`, `context`, `include_hidden`, `include_ignored`, `offset`, `limit` |
| `bash` | `command` | `timeout_seconds`, `wait_ms`, `output_limit_bytes`, `notify` |
| `exec` | `executable` | `args`, `cwd`, `env`, `stdin`, `tty`, `cols`, `rows`, `wait_ms`, `timeout_seconds`, `output_limit_bytes`, `notify` (non-TTY) |
| `process` | `action` | `process_id`, `text`, `key`, `cols`, `rows`, `wait_ms`, `output_limit_bytes`, `output_mode`, `notify` (`watch`) |
| `web` | `action`; `url` for `fetch` and `download`; `urls` or `crawl_id` for `crawl` | `method`, `headers`, `body`, `timeout_seconds`, `max_bytes`, `max_pages`, `max_depth`, `same_origin`, `path_prefix` |
| `browser` | `action`; `url` for `navigate`; `key` for `press`; `text` for `fill`/`type`; `expression` for `evaluate`; `method` for `cdp` | `url`, `visible`, `profile`, `browser_id`, `tab_id`, `selector`, `text`, `key`, `modifiers`, `params`, `timeout_ms`, `x`, `y`, `delta_y`, `width`, `height`, `filter`, `limit`, `cursor` |
| `agent` | `action` | See [Collaborating agents](../usage/COLLABORATION.md#agent-actions). |
| `ask_user` | `questions` | See [Questions and plans](../usage/QUESTIONS_AND_PLANS.md#question-format). |
| `todo_list` | `action`: `get`, `set` or `update`; `title` and `tasks` for `set`; `tasks` for `update` | See [Plan format](../usage/QUESTIONS_AND_PLANS.md#plan-format) for task fields and examples. |
| `steps` | `steps` | See [below](#steps). |

## Steps

Use `steps` to run prepared calls in order when later arguments are known.
Independent calls in the same model response also avoid intermediate requests
and can run [in parallel](#scheduling). When a result determines the next
arguments, wait for that result before issuing the next call. Each step has
`tool` and `arguments`, the same arguments as that tool alone, and keeps its own
mode check and card. There is no fixed entry-count limit.
The schema lists the tools available as steps. `ask_user` needs its own call;
nested `steps`, unknown tools and empty arrays are refused before anything runs.

The call has one result, a `steps` array in the same order. Each entry names its
`tool` and has its `result`, or `outcome: "not_run"` if the sequence stopped
before reaching it. A step fails on an `error`, a refused or unknown `outcome`,
a timeout, a cancellation, a non-zero exit or, for `edit`, any file that failed;
a multi-file `read` reports each path and goes on.

When `bash` or `exec` yields from the default wait, it reports `yielded: true`
and a `process_id`. The process keeps running and later steps are `not_run`,
but the pending result is not an error. Moving a wait to the background has
the same effect. If a command just returns a running process ID after an
explicit `wait_ms` (including `0`), later independent steps may run. Check the
process outcome before doing work that depends on its success.

`ask_user` and `steps` cannot be steps. Media files need a `read` of their
own, because the model is shown them only after a single read. A browser
`screenshot` step still saves its PNG and returns the `reference` to read. If
Jecode closes during the call, its outcome is unknown and the model is told to
check before repeating it.

## Scheduling

These calls run in parallel automatically when adjacent, up to four at a time:
`list`, `search`, single-path `read` (except `history:` and `skill:` references),
`process list` and `web fetch` or `download` using GET
or HEAD without a body.

`parallel: true` on adjacent calls declares them independent, including writes
and commands; they run in waves of at most four. A call without it ends the
declared group. `parallel: false` always runs in order. `agent`, `ask_user`,
`steps`, `todo_list`, multi-path `read`, `history:` and `skill:` reads always run
in order. Jecode never infers independence from different paths.

In a declared group, each result is saved as it completes and shown in the TUI;
the model receives all results in the original order. One failure does not undo
another call. If Jecode stops mid-group, completed calls keep their results,
calls that had started have an `unknown` outcome and calls that had not started
are marked `not executed`. Nothing is replayed.

## read

| Argument | Default | Notes |
| --- | --- | --- |
| `offset` | 1 | First line, 1-based. |
| `limit` | 200 | Lines per page; a larger value returns 2,000. |
| `byte_offset` | — | Zero-based byte position; overrides `offset` and returns unnumbered text with a byte range. |
| `encoding` | `utf-8` | Only for a single `output:` path. Also accepts `utf-16le` and `windows-1252`. |

Text pages hold up to 64 KiB of content. If `truncated` is true, continue
with `next_offset` in line mode. If `partial_line: true` marks a split line,
use `next_byte_offset` as `byte_offset` instead to avoid repeating the same
line. Byte mode returns `offset: null` and uses only the byte cursor.

At EOF, `truncated` is false, neither continuation field is present and
line mode reports `total_lines`. The `partial_line` flag appears only for a
split line. These limits apply per page, not per file. Images and PDFs are
not paged.

Instead of `path`, `paths` reads any number of files in one call (not both).
Each file uses the default window and the results come back in order, each with
its own result or error. In Inspect, local files must be under the launch
directory, just as for a single read. Jecode references below remain available,
including authorized attachments. Reading outside paths such as files in a
sibling worktree requires Full. Images and PDFs still need their own `path` call
to be shown. Every attempted path has a result or error.
Results up to 96 KiB come back inline in `files`; the rest, in call order, are
saved to `result_file` as one JSON object per path, and `saved_files` and
`notice` say how many and from which path on. Read `result_file` with `offset`
and `limit` like saved command output. `files_read`, `files_not_read` and
`lines_read` count the entire batch when results are saved, including failures
in the result file. Successful skill references remain available to the
conversation's instruction checkpoints after compaction or resume.

If saving fails, completed inline reads remain in `files` alongside `error`.
`paths_processed` counts attempted paths and `next_path_index`, when non-null,
is the zero-based index of the first remaining path in the original `paths`.
An existing saved prefix keeps its `result_file` reference with
`result_file_incomplete: true`; that file may end with a partial entry.

Images and PDFs are recognized from their contents. The result returns an
`attachment:ID` reference to a stored copy, which stays readable after the
original changes or the temporary area is cleared. Other binary files and
invalid UTF-8 fail.

`path` also accepts these references:

| Reference | Content |
| --- | --- |
| `tmp:relative/path` | A file in the conversation's [temporary area](../usage/TEMPORARY.md). Also accepted by `write` and `edit` in Full. A read that finds nothing there falls back to the areas of the agents above, or for a main agent of its collaborators; if several match, the error names them. |
| `tmp:AGENT:relative/path` | A file in one collaborator's temporary area, for example `tmp:a2:report.txt`. Read-only. |
| `output:SESSION_ID:OUTPUT_ID:stdout` or `:stderr` | A command's complete saved stream, including one saved by the main agent or, for a main agent, by its collaborators. |
| `history:N` | The original message at zero-based index `N`. |
| `history:requests` | All your original requests, in order. |
| `history:memory` | The current compaction summary. |
| `history:processes` | Recorded process outcomes, one JSON object per line, including results saved before the model received them. Reading them does not restart a process. |
| `skill:NAME`, `skill:NAME/path` | A skill's `SKILL.md`, or a file inside the skill. |
| `attachment:ID` | An attached file; images and PDFs are shown again. |

History pages survive compaction and resume, exclude provider-specific
reasoning, and mask known credentials. Input you took back into the composer is
excluded. Only `tmp:relative/path` can be written, and only in Full.

### Windows command output

Command previews and process windows assume UTF-8. If they contain NULs or
invalid UTF-8, `encoding_hint` points to `read`. Use the exact `stdout_file` or
`stderr_file` reference and the producer's encoding, for example:

```json
{"path":"output:SESSION_ID:OUTPUT_ID:stdout","encoding":"utf-16le","limit":1}
{"path":"output:SESSION_ID:OUTPUT_ID:stderr","encoding":"windows-1252","offset":2}
```

Repeat `encoding` on every page. `byte_offset`, `bytes_returned` and
`next_byte_offset` count saved bytes, not the UTF-8 text returned to the model.
A UTF-16LE byte position must be even and not split a surrogate pair. A leading
UTF-16LE BOM is optional and counts as two saved bytes but is not displayed.
Line numbering and CRLF endings are preserved. Both the source range and the
rendered page are bounded to 64 KiB.

No encoding is inferred. Malformed UTF-16LE, undefined Windows-1252 bytes and
binary controls such as NUL in decoded text produce errors. Not all binary data
is distinguishable from text. Decoding never rewrites the stream or moves a
process cursor. Project files and `search` still require UTF-8.

## write and edit

Both tools require Full, including for temporary files.

`write` creates or replaces a complete UTF-8 file and returns `bytes_written`.
`edit` takes `edits: [{"old_text": "...", "new_text": "..."}, ...]`, applies
them in order and installs the result once.

To change several files in one call, send `files: [{"path": "...", "edits":
[...]}, ...]` instead of `path` (any number of entries, each file once, not
combined with top-level `edits`; a top-level `path` beside `files`
is ignored). Each file is applied all or nothing like a single
`edit`; a failed file does not stop the others, and the result lists each file
in order with its own outcome or error.

Successful edits report `changed`: `true` when a replacement was installed,
`false` when none was needed. Emptying a file still reports `true` even though
`bytes_written` is zero.

An ambiguous edit returns two bounded literal `match_context` excerpts with
match byte offsets and `excerpt_byte_offset`. `match_context_source` says
`original` for the first replacement or `staged` after preceding replacements;
only `original` offsets apply to `read` with `byte_offset`, because staged text
is not on disk. Long matches also provide a bounded `after_text` excerpt at
`after_byte_offset`, so the text after the match remains available without
repeating the whole match. Use these excerpts to make the next exact match unique.
`current_content` still previews the unchanged original file; no replacement
was saved. For a missing match, read the required section before retrying.

`edit` requires UTF-8 text without NUL bytes. `write` can replace an existing
binary file with the supplied content. Both refuse read-only files and paths
outside the allowed roots.

Large edits keep the original file and the replacements as a virtual view, so
memory stays bounded regardless of file size; only per-edit range metadata grows
with the number of edits.

## list and search

Paths default to `.` and project results are workspace-relative with `/`
separators. In Full, a search or listing outside the project returns absolute
paths so `read` opens the same file. Globs still match relative to the outside
directory (or the parent of a single outside file).
Absolute paths inside the project are accepted. In Inspect, the launch directory
(current directory or `-C DIR`) limits local paths.

| | `list` | `search` |
| --- | --- | --- |
| Default page size | 200 entries | 100 matching lines |
| Maximum returned per page | 2,000 | 1,000 |
| Other defaults | `recursive: false` | `case_sensitive: true`, `context: 2` (0–10) |

- `pattern` is a path glob with `*`, `?`, `**` and bracket classes. Without `/`
  it matches the basename; with `/` it matches the workspace-relative path.
  Windows matching ignores ASCII case. Patterns filter results without pruning
  directories from a recursive walk.
- Each `list` entry has a `path` and `type`. Only files report `size` in bytes,
  including zero. Direct children have implicit `depth` 1. Deeper entries report
  their depth relative to the listed directory. Recursive listings show shallower
  entries first. An `exclude` glob prunes matching entries before traversal;
  a trailing `/` matches only directories.
- `query` is literal, non-empty, single-line text. `case_sensitive: false`
  ignores ASCII case only.
- Links and Windows junctions are listed but never followed.
- An explicitly selected path bypasses its own hidden, ignored or excluded
  status; its contents are still filtered.
- Results are capped at 64 KiB per page. Continue with `next_offset` and the
  same arguments until it is `null`; restart after the workspace changes. A
  `limit` above the page maximum returns a full page.
- Search returns `blocks`. Each block contains a `path` and contiguous `lines` in
  source order. Overlapping windows share their lines. Every line has a 1-based
  `line` and `text`. Only a hit on this page carries `byte_offset`, the zero-based
  byte position of its first match. Zero is a valid offset.
- `offset`, `limit`, `matches_returned` and `next_offset` count matching lines,
  not blocks. Context may cross a page boundary. A line included only as context
  on one page can be a hit on another. `context: 0` returns just the hits.
- Long lines are searched in chunks. Shortened previews set `text_truncated: true`;
  otherwise the flag is absent. If one window exceeds the page budget its block
  sets `clipped: true` and shortens context to preserve the matching preview.
  Pass the block's `path` and the hit's `byte_offset` to `read` to resume at the
  match, or use `offset: line` to read a line from the start. If the path itself
  makes a page too large, retry with a shorter path.
- Both tools report only nonzero counts in `skipped`. An absent category
  means its count is zero. Search counts binary and non-UTF-8 files here.
- Check `errors_count` even on the last page. If nonzero, `errors` contains
  the diagnostics that fit. Only omitted diagnostics set `errors_truncated: true`.
  `complete` is false when more pages exist or errors prevented a full result.
  An empty result proves absence only within the readable scope.

`search` also accepts an `output:` reference to a saved `stdout` or `stderr`
stream as its `path`. It resolves the reference exactly as `read` does, with the
same conversation ownership and link checks in both modes,
and searches the complete saved stream with the same streaming, context, case,
paging and size rules. Blocks, errors and the result `path` name the logical
reference, never the storage location, and `byte_offset` can be passed to `read`
on that reference. A stream that is binary or not UTF-8 text is reported in
`errors`, so `complete` is `false` rather than an empty result proving absence.
`pattern` selects project paths, so it is refused for a
reference; `include_hidden` and `include_ignored` are accepted and have no
effect, as for any explicitly named path. `list` on a reference is an error,
and `write` and `edit` still refuse saved output.

Use `tmp:` or `tmp:subdir/` to list or search the agent's own temporary area
in either mode. The same glob, recursion and paging rules apply. Globs with
slashes are relative to the temporary root. Project ignore rules do not apply.
Blocks have reusable `tmp:` paths. A single file such as a `text_path` from
`web` can still be searched directly with the same access checks as `read`,
including collaborator references and absolute paths recognized in this area.
Directory walks never extend to a collaborator's area or follow links.

## bash and exec

Both tools require Full. The OS user's access applies outside the launch
directory too. Every launch, including `exec` with `tty: true`, belongs to the
[conversation](../usage/TOOLS.md#processes). To start a GUI, server or watcher
without waiting, set `wait_ms: 0`, then verify readiness. For example, request
the server's health endpoint and check its response. A process ID alone does
not establish readiness.

| Argument | Behavior |
| --- | --- |
| `timeout_seconds` | Positive integer measured from launch. Without it there is no timeout. |
| `wait_ms` | Wait this many milliseconds, then return a `process_id` and the next output window, leaving the command running. `0` returns at once. Defaults to `0` for `tty: true`. Otherwise, omitting it waits up to 10 seconds and returns the result below if the command ends in time. |
| `output_limit_bytes` | Preview size per stream, default 16 KiB, at most 256 KiB. Larger values are clamped. |
| `notify` | Optional [live alert filter](#live-alert-filters) for a non-TTY process in the interactive Jecode UI. |

A non-TTY command that ends within the default wait returns `exit_code`, `cancelled`,
`timed_out`, byte counts and a preview of each stream; truncated previews keep the
beginning and end. `stdout_file` and `stderr_file` reference the complete saved
streams. Known credentials are masked before output is saved. If saving output or
confirming cleanup fails after launch, the result is `outcome: "unknown"`.

One still running after those 10 seconds returns `yielded: true` and the fields of
a `process` result, and keeps running. Interrupting the turn during that wait stops
the command; interrupting a wait the model chose returns `wait_cancelled: true` and
leaves it running. `moved_to_background: true` means the user released the wait
from `/process`. See [Steps](#steps) for how yielded commands, backgrounded
waits and an explicit `wait_ms` affect the rest of a batch.

A command includes its root and [supervised descendants](../usage/PLATFORMS.md).
The root can exit first, for example when a launcher starts an application.
If descendants still keep the command open half a second later, the waiting
call returns a `running` result with `yielded: true` and these native facts:

| Field | Meaning |
| --- | --- |
| `root_process` | `pid`, `status: "exited"`, `exit_code` (`null` for a Unix signal) and `exited_after_ms`. |
| `waiting_for` | What keeps the process open: `supervised descendant processes` on Windows; on Unix, `command output held open by descendant processes`. |
| `descendants` | Windows only: `running`, the Job Object's process count, and up to 16 `processes` with `pid` and `image`. Console hosts end with their console clients and are not counted; a job left with only console hosts reports no root exit. |

A root exit does not release the descendants. A timeout, `process stop` or
conversation cleanup still stops them. A process that times out or is stopped
keeps `root_process` in its result and completion report. Jecode never infers
completion from output text.

**bash** runs the [command language](SHELL.md) with closed stdin and a fresh
state per call. Its environment drops `BASH_ENV`, `ENV` and provider
credentials and sets `TERM=dumb`.

**exec** runs `executable` with `args` passed literally: no shell parsing,
quoting or expansion. Details:

- A bare name is found through `PATH`. On Windows only the `PATH` entries are
  searched, in order; a name without a dot is tried as `name.exe`, and a dotted
  name such as `python3.11` is tried as written before adding `.exe`.
- `cwd` is absolute or relative to the project. An executable path with a
  directory resolves against `cwd`.
- `env` maps names to strings to set, or to `null` to remove. Provider
  credentials are removed first.
- `stdin` sends a UTF-8 string and closes the stream; without it, stdin is
  closed at once.
- `tty: true` starts an interactive terminal and always returns a
  `process_id`. Its stdout combines the program's stdout and stderr. `cols` and
  `rows` default to 80 by 24 (1–1000). `stdin` cannot be combined with `tty`;
  use `process write`. Requires Full.

### Persistent launches

`exec` and `bash` reject the retired `persistent` argument, even `persistent: false`.
Omit it entirely. Setting `wait_ms: 0` changes only the wait, not ownership.
The model's `process` tool cannot list, poll or stop legacy launches. Use the
[manual controls](../usage/INTERFACE.md#legacy-launches) in the original
conversation.

## process

In Inspect only `list` and `poll` are available to the model. This does not
stop processes launched in Full or limit your own `/process` controls.

| Action | Behavior |
| --- | --- |
| `list` | IDs, commands up to 200 characters, statuses, elapsed seconds and output references for this conversation's running and recent processes. The oldest finished ones leave the list once the model has seen them; 32 are kept. |
| `poll` | New output and status for `process_id`. Optional `wait_ms`, default 0. The wait also ends when the root process exits during it while descendants keep running. |
| `watch` | Attach or replace a [filter](#live-alert-filters) on a running non-TTY `process_id` with `notify`. Only future lines qualify. |
| `unwatch` | Remove the filter for `process_id` without stopping the command. |
| `stop` | Stop the process and its descendants, waiting up to 10 seconds. If the status is `stopping`, poll again. |
| `write` | Send `text`, or one `key`, to an interactive process. Keys: Enter, Tab, Escape, Backspace, Up, Down, Left, Right, Home, End, Delete, Ctrl+C, Ctrl+D, Ctrl+Z. Text of any length is delivered in order, 64 KiB at a time, each part confirmed before the next. If a part is not confirmed or Ctrl+C interrupts the write, the error says how many bytes were confirmed first; no later part is queued. |
| `resize` | Resize an interactive process to `cols` by `rows` (1–1000). |
| `interrupt` | Send the terminal interrupt, as Ctrl+C would. |

Statuses are `running`, `stopping`, `exited`, `timed_out`, `stopped` and
`unknown`. Only `exited` has an `exit_code`; it is the root process's code. A
`running` result with `root_process` means the root has exited and descendants
keep the process open; see [bash and exec](#bash-and-exec). `unknown` means
completion or cleanup could not be confirmed. An empty output preview says
nothing about readiness; check `status`.

If the root exits while the boundary stays open for 500 ms and no waiting call
reported that fact, a separate root-exit notice joins the next accepted request.
It carries the root outcome and saved-output references without advancing output
cursors. It is delivered once, independently of the tree's final outcome, and can
continue an idle conversation under the same rules as final process notifications.
`/process` also shows the root's outcome and available remaining-process details.
On Unix, an open capture pipe establishes only that command output remains open;
it does not identify or count the processes holding it.

Each result returns the next window of saved output per stream, 16 KiB by
default (`output_limit_bytes` up to 256 KiB). `*_offset`, `*_next_offset` and
`*_remaining_bytes` describe the window. The default `output_mode: "next"` never
skips unread output. `output_mode: "tail"` on `poll` or `stop` returns the
newest bytes instead and reports skipped bytes in `*_skipped_bytes`; the full
log stays readable.

A tiny byte limit can be exceeded to return one UTF-8 character. An incomplete
trailing character waits while the process runs; once the stream is final, it is
returned as a replacement character so the output cursor can reach the end.

When no call is waiting for a process that ends, its outcome joins the session
state of the next accepted request, once: identity, status, exit code when known,
elapsed time, command, `stdout_file`, `stderr_file` and up to 1 KiB from the end of
each stream, credential-masked. It moves no output cursor, so `poll` still returns
everything unread. A `poll`, `stop` or `list` that reports the final status replaces
this delivery. An idle main conversation continues when a process ends by itself,
unless the turn was stopped or failed, or queued input, an open menu or a
question comes first. The environment's `background_resume` is `automatic`
for idle continuation, `on_input` when plain chat must wait for another entered line,
and `none` for single prompts and collaborators, whose answer ends the run even if a
process ended while it was written. With `on_input` or `none`, the model waits for an
outcome needed by its answer rather than promising a follow-up that cannot start by
itself. Saved outcomes stay readable through `history:processes`, and a compaction
keeps an outcome that has left the window in its summary. Resuming a saved session
does not reattach processes or automatically replay an outcome the model never
received; the model can read its recorded result from `history:processes` before
deciding whether another command is needed.

A `write` receipt confirms delivery to the bridge input pipe, not that the
program processed it. A part already in flight may still arrive after Ctrl+C.
On Unix, `interrupt` follows the terminal's current `ISIG`,
`VINTR` and `NOFLSH` settings; in raw mode the program receives byte `0x03`. On
Windows it sends Ctrl+C through ConPTY. Interrupting a `poll` wait leaves the
process running.

### Live alert filters

In Full mode in the interactive TUI, `bash` and non-TTY `exec` accept `notify` at
launch. Use `process` with `action: "watch"` to configure one running command
without relaunching it. For example:

```json
{"action":"watch","process_id":"process-123","notify":{"contains":["error","failed"],"stream":"stderr"}}
```

Supply exactly one filter:

- `contains`: 1–8 nonblank literal strings, each at most 128 UTF-8 bytes,
  without control characters. Any substring matches, ignoring ASCII letter
  case. Defaults to both streams. No regular expressions or program parsers.
- `prefix`: 1–64 ASCII letters, digits, underscores or hyphens. The line must
  start with that exact token and a space; only its nonempty message is shown.
  Defaults to stdout. Use `notify: {"prefix":"CHANGE"}` instead of the retired
  `notify_prefix` argument.

Optional `stream` selects `stdout`, `stderr` or `both`. Jecode matches complete,
credential-masked UTF-8 lines of at most 4,096 bytes including the newline.
Streams do not share fragments. Changing a filter or muting discards pending
alerts and partial lines, not saved output. `watch` returns `alerts: true` or
`false` (muted); `unwatch` returns `alerts: null`. A running process with a filter
also reports its boolean `alerts` state in `list`. Only the user can unmute it.
See [live process alerts](../usage/TOOLS.md#live-process-alerts).

## web

| Action | Behavior |
| --- | --- |
| `fetch` | Returns status, final URL, MIME type, size, a text preview and up to 100 links, with paths to the raw response (`tmp:web/`), the extracted text and the extracted links. Text extraction reads at most the first 4 MiB. |
| `download` | Saves the raw response and returns its path and metadata, without extraction. |
| `crawl` | Starts from `urls`, or continues a previous crawl with `crawl_id`. Returns up to 20 page summaries and a `manifest_path` (JSON lines) with every fetched page. |

- `fetch` and `download` default to GET. Inspect permits only GET or HEAD
  without `body`. In Full a `body` without `method` selects POST. HEAD saves
  only the response headers. `headers` values are strings.
- `timeout_seconds` is a total budget per request (default 30 seconds),
  including redirects and the response body. Receiving data does not restart
  the clock.
- On timeout or connection failure, `fetch` and `download` return `error`,
  `elapsed_ms`, `timeout_seconds` and `phase`: `before_headers` (no complete
  response headers), `before_body` (headers but no body bytes) or `body`.
  `bytes_received` counts the body bytes of the interrupted response only, not
  of earlier redirects. `expected_bytes` is its `Content-Length`, or `null` if
  unknown. No partial file is kept.
- `max_bytes` fails the request when the response is larger; without it there is
  no size limit.
- Redirects: POST becomes GET after 301, 302 or 303; 307 and 308 keep the method
  and body. Custom headers follow redirects only within the same origin.
- `crawl` uses GET only. Defaults: `same_origin: true`, `max_depth: 1`,
  `max_pages: 20` per call. By default, links and redirects must stay on the
  starting origins. Even with `same_origin: false`, only those origins receive
  the supplied headers. Resume reuses the saved headers, timeout, size limit
  and scope. Change `max_pages` per call; start a new crawl to change other
  options or seeds.
- Optional `path_prefix` selects a case-sensitive path subtree, not a string
  in the query. `/docs` and `/docs/` both cover `/docs` and `/docs/api`, not
  `/docs-old`. Use an absolute URL path without query, fragment, repeated
  slashes or dot segments. Every seed must match. Links outside the subtree
  are skipped; a redirect outside it is reported as a page error before
  requesting the target. Encoded separators and escaped dot segments are
  excluded under a prefix. This is a path filter, not an origin restriction.
- For HTML, `preview_source` indicates `main`, `article` or `full`. When a
  main region is clear, its content takes priority over nested navigation,
  including during link discovery. `preview_truncated` indicates omissions
  from the 6,000-byte preview. `text_path` and `links_path` cover the saved
  extraction. To bound expansion from HTML base URLs, link resolution stops
  at 16 MiB of expanded URLs per page before deduplication. If this happens,
  `links_truncated` and `extraction_truncated` are true; the raw response and
  text extraction are unaffected. Crawl summaries cap titles at 256 bytes
  (`title_truncated: true`); the manifest keeps the extracted title.
- Crawl summaries include `extraction_truncated: true` when the text input or
  expanded links reached their limit. A short preview alone does not set it.
  If the text is partial, check the raw `path` before ruling out a match.
- Search the returned `pages_path` with `pattern: "*.txt"` for local matches
  across the crawl, including earlier calls. It is null before the first page.
  Use the block's `path` and the hit's `byte_offset` with `read`. Match that path to
  `text_path` in the page summaries or search `manifest_path` for the source URL.

## browser

All browser actions require Full.

Actions: `open`, `tabs`, `navigate`, `snapshot`, `click`, `fill`, `press`, `type`,
`scroll`, `wait`, `screenshot`, `evaluate`, `cdp`, `logs`, `close`, `stop`.

- `open` starts a browser, headless unless `visible: true`, and returns
  `browser_id` and `tab_id`. `profile` selects a named persistent profile.
  Without `browser_id`, the newest browser is used; without `tab_id`, an
  available page tab.
- `width` and `height` (both or neither, 1–10,000,000 CSS pixels, the DevTools
  range) set the page
  viewport on `open` or before a `screenshot`, and stay with the tab.
- `snapshot` returns page text (up to 12,000 characters) and up to 100
  interactive elements, each with a reference such as `@1`, its role,
  accessible name, type, current value (never for passwords) and state. The full
  snapshot is saved to `snapshot_path`. Chromium's computed role, name and state
  are added for the first 500 elements, one DevTools call each; on larger pages
  `accessibility_details` says so and later elements keep their DOM fields.
  `selector` accepts a reference or a CSS selector.
- `press` sends key-down and key-up events for a character, a named key such as
  `Enter` or `ArrowLeft`, or a chord such as `Ctrl+z`, `Meta+z` or `Shift+Tab`.
  `modifiers` is an optional CDP bitmask: Alt = 1, Ctrl = 2, Meta = 4,
  Shift = 8; combine flags by adding them. Chord flags and the mask combine.
  Key and modifier names ignore case; `Left`, `Up`, `Right`, `Down`, `Esc`, `Del`
  and `Option` are aliases. Printable keys insert text; shortcuts do not insert
  their letter. ASCII physical codes use the US keyboard layout; Unicode characters
  preserve their text without inventing a physical code.
- `type` sends `text` as successive key-down/key-up pairs. Newlines press
  `Enter` (CRLF counts once), and tabs press `Tab`. For `press` and `type`, an
  optional `selector` focuses the element once; subsequent input follows page
  focus, including navigation performed by the app. An element that neither takes
  focus nor contains it is an error. The whole keyboard action shares `timeout_ms`
  (default 15,000). Keys already delivered stay applied, so an error after a partial
  sequence says how many key-down/key-up pairs completed. If key-up fails, the
  current key may already have acted; inspect the page before retrying.
  A key that navigates replaces the page later keys
  would reach: send those in a new call after `wait`.
- `fill` replaces an input's value using text insertion, without per-character
  keyboard events. Use `type` and `press` when verifying an editor, shortcuts or
  keyboard navigation. For example, after clicking cell A1,
  `{"action":"type","text":"first\nsecond\tthird"}` types `first`, presses
  Enter, types `second`, presses Tab, then types `third` wherever focus moved.
- A JavaScript dialog (`alert`, `confirm`, `prompt`, `beforeunload`) blocks its page.
  The action that meets one fails at once with its type and text, and later actions
  on that tab fail the same way while it remains open. Use `cdp` with
  `Page.handleJavaScriptDialog` and `params` such as `{"accept":true}`, or close it
  in a visible window. Before refusing a later action, Jecode refreshes pending
  dialog events through a browser-side command, so an external close also resumes
  the tab. A second dialog remains pending until it is answered in turn.
- `wait` waits for `text` in the page or the selected element, up to
  `timeout_ms` (default 15,000). On timeout it reports the elapsed time, tab,
  URL and whether the selector or the text was missing.
- `scroll` takes `delta_y` and optional `x` and `y`. `evaluate` runs a
  JavaScript `expression`. `cdp` sends a raw DevTools `method` with `params`.
- `screenshot` saves a PNG under `tmp:browser/` and returns a `reference`
  (`attachment:ID`) that outlives temporary cleanup. A standalone call shows
  the image on the next request. In `steps`, the result includes the
  `screenshot_path` and `reference` instead of showing the image. Pass the
  reference as `path` to a separate `read` to view the same PNG.
- `logs` pages through the tab's console, exception and network events, kept
  from Jecode's first connection to the tab (newest 1,000). `filter` is
  `default`, `console`, `errors`, `network` or `all`; `limit` defaults to 50
  (at most 200). Pass `next_cursor` as `cursor` to continue. `missed` counts
  evicted events and a `gap` entry marks a reconnection. A page can hold fewer
  entries than `limit`, even zero, while `more` is true.
- `close` closes a tab; `stop` ends the browser.
