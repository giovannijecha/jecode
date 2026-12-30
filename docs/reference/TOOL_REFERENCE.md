# Tool reference

Exact arguments, defaults and limits of the tools Jecode gives the model. For an
overview, read [Tools](../usage/TOOLS.md) first. The model receives these
contracts in the prompt and tool schemas. Use this page to interpret results,
diagnose behavior and write [skills](../usage/SKILLS.md).

This reference covers the full catalog. [Inspect](../usage/MODES.md#inspect)
limits each call independently. Collaborators use the same
mode but never have `agent`.

## Arguments

See [Scheduling](#scheduling) for how calls in one response are grouped and ordered.
Unknown arguments are rejected before the tool executes. Jecode groups consecutive tool calls into quiet [`tool use`](../usage/TOOL_ACTIVITY.md) dividers without requiring display labels from the model.

| Tool | Required | Optional |
| --- | --- | --- |
| `read` | `path` | `offset`, `limit`, `byte_offset` |
| `write` | `path`, `content` | — |
| `edit` | `path`, `edits` | — |
| `list` | — | `path`, `recursive`, `pattern`, `exclude`, `include_hidden`, `include_ignored`, `offset`, `limit` |
| `search` | `query` | `path`, `pattern`, `exclude`, `case_sensitive`, `context`, `include_hidden`, `include_ignored`, `offset`, `limit` |
| `execute` | `executable` | `args`, `cwd`, `env`, `wait_ms` |
| `process` | `action` | `process_id`, `wait_ms` |
| `web` | `action`; `url` for `fetch` and `download`; `urls` or `crawl_id` for `crawl` | `method`, `headers`, `body`, `timeout_seconds`, `max_bytes`, `max_pages`, `max_depth`, `same_origin`, `path_prefix` |
| `browser` | `action`; `url` for `navigate`; `selector` for `click`/`fill`; `selector` or `text` for `wait`; `key` for `press`; `text` for `fill`/`type`; `expression` for `evaluate`; `method` for `cdp` | `url`, `visible`, `profile`, `browser_id`, `tab_id`, `selector`, `text`, `key`, `modifiers`, `params`, `timeout_ms`, `x`, `y`, `delta_y`, `width`, `height`, `filter`, `limit`, `cursor` |
| `agent` | `action` | See [Collaborating agents](../usage/COLLABORATION.md#agent-actions). |

## Scheduling

Send separate calls in one response when the arguments are already known.
Each call has its own ID, mode check and result. If the next arguments depend
on what a tool returns, wait for that result before deciding what to send.

Adjacent eligible read-only calls run automatically in parallel waves of up to
four workers: `list`, `search`, ordinary `read`, `process list` and bodyless
GET or HEAD requests for `web fetch` and `web download`. State-changing calls,
`execute`, `browser`, `agent` and reads of `history:` or
`skill:` always run in order, one at a time.

Results always enter the conversation in the original call order. One failure
does not roll back earlier calls or skip later calls; check each result before
continuing. The former `steps` tool and `parallel`/`execution` scheduling
arguments are rejected, not translated. Previously recorded results remain
readable.

## read

| Argument | Default | Notes |
| --- | --- | --- |
| `offset` | 1 | First line, 1-based. |
| `limit` | 200 | Lines per page, capped at 2,000. |
| `byte_offset` | 0 | Zero-based byte offset within line `offset`; must fall on a UTF-8 character boundary within that line. |

Text pages hold up to 64 KiB of numbered UTF-8 lines (`{line}: ...`). If
`truncated` is true, continue with `next_offset`. When a long line is split
across pages, `partial_line: true` and `next_byte_offset` give the continuation
byte offset within `next_offset` (`offset: next_offset, byte_offset:
next_byte_offset`).

At EOF, `truncated` is false, neither continuation field is present and
`total_lines` is reported. The `partial_line` flag appears only for a split
line. These limits apply per page, not per file. Images and PDFs are not paged.

Each call reads one `path`. For independent files or ranges, send separate
`read` calls in the same model response. Each has its own access check,
page limit, result and continuation. A missing file does not stop independent
reads.

In Inspect, local files must be under the launch directory. Jecode references
below remain available, including authorized attachments. A sibling worktree
outside the launch directory requires Full.

Images and PDFs are recognized from their contents. The result returns an
`attachment:ID` reference to a stored copy, which stays readable after the
original changes or disappears. Other binary files and
invalid UTF-8 fail.

`path` also accepts these references:

| Reference | Content |
| --- | --- |
| `tmp:relative/path` | A file in the conversation's [temporary area](../usage/TEMPORARY.md). Also accepted by `write` and `edit` in Full. A read that finds nothing there falls back to the areas of the agents above, or for a main agent of its collaborators; if several match, the error names them. |
| `tmp:AGENT:relative/path` | A file in one collaborator's temporary area, for example `tmp:a2:report.txt`. Read-only. |
| `output:SESSION_ID:OUTPUT_ID:stdout` or `:stderr` | A command's complete saved stream, including one saved by the main agent or, for a main agent, by its collaborators. |
| `history:N` | The original message at zero-based index `N`. |
| `history:requests` | All your original requests in order, plus an index of long tool results (`>= 200` lines) pointing to their `history:N` references. |
| `history:memory` | The current compaction summary. |
| `history:processes` | Recorded process outcomes, one JSON object per line, including results saved before the model received them. Reading them does not restart a process. |
| `skill:NAME`, `skill:NAME/path` | A skill's `SKILL.md`, or a file inside the skill. |
| `attachment:ID` | An attached file; images and PDFs are shown again. |

History pages survive compaction and resume, exclude provider-specific
reasoning, and mask known credentials. Input you took back into the composer is
excluded. Only `tmp:relative/path` can be written, and only in Full.

## write and edit

Both tools require Full, including for temporary files.

`write` creates or replaces one complete UTF-8 file (creating missing parent
directories) and returns `status` (`created`, `replaced` or `unchanged`) and
`bytes`.

`edit` takes `path` and `edits: [{"old_text": "...", "new_text": "..."}, ...]`,
applies them in order to one existing file, installs the result atomically, and
returns `status` (`edited` or `unchanged`) and `applied` (the number of edits
applied, or `0` when unchanged). To edit several files, send separate `edit`
calls in the same response; the retired `files` batch argument is rejected.

An ambiguous edit returns two bounded literal `match_context` excerpts with
absolute file byte offsets (`offset` and `excerpt_byte_offset`).
`match_context_source` says `original` for the first replacement or `staged`
after preceding replacements. Long matches also provide a bounded `after_text`
excerpt at absolute `after_byte_offset`, so the text after the match remains
available without repeating the whole match. Use these excerpts to make the next
exact match unique, or use `search` and `read` (with line `offset` and
line-relative `byte_offset`) if more context is needed. `current_content` still
previews the unchanged original file (with `current_tail` at absolute
`current_tail_byte_offset` when truncated); no replacement was saved. For a
missing match, read the required section before retrying.

`edit` requires UTF-8 text without NUL bytes. `write` can replace an existing
binary file with the supplied content, and skips touching disk when an existing
writable file already has identical text (`status: "unchanged"`). Both refuse
read-only files and paths outside the allowed roots.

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
| Other defaults | `recursive: false` | `case_sensitive: true`, `context: 0` (0–10) |

- `pattern` is a path glob with `*`, `?`, `**` and bracket classes. Without `/`
  it matches the basename; with `/` it matches the workspace-relative path.
  Windows matching ignores ASCII case. Patterns filter results without pruning
  directories from a recursive walk.
- `exclude` accepts path globs on both `list` and `search`, pruning matching
  entries before traversal; a trailing `/` matches only directories.
- Each `list` entry has a `path` and `type`. Only files report `size` in bytes,
  including zero. Direct children have implicit `depth` 1. Deeper entries report
  their depth relative to the listed directory. Recursive listings show shallower
  entries first.
- `query` is non-empty, single-line literal text. `case_sensitive: false` ignores
  ASCII case only.
- Links and Windows junctions are listed but never followed.
- An explicitly selected path bypasses its own hidden, ignored or excluded
  status; its contents are still filtered.
- Results are capped at 64 KiB per page. Continue with `next_offset` and the
  same arguments until it is `null`; restart after the workspace changes. A
  `limit` above the page maximum returns a full page.
- Search returns `blocks`. Each block contains a `path` and contiguous `lines` in
  source order. Overlapping windows share their lines. Every line has a 1-based
  `line` and `text`. Only a hit on this page carries `match_byte_offset`, the
  zero-based byte position of its first match within the line. Zero is a valid
  offset. When a long line is truncated to a 1 KiB preview centered on the
  match, the line also reports `byte_offset` (the window's starting byte within
  the line) and `text_truncated: true`.
- `offset`, `limit`, `matches_returned` and `next_offset` count matching lines,
  not blocks. Context may cross a page boundary. A line included only as context
  on one page can be a hit on another. `context: 0` (the default) returns just
  the hits.
- Long lines are searched in chunks with a 1 KiB centered preview. Shortened
  previews set `text_truncated: true`; otherwise the flag is absent. If one
  window exceeds the page budget its block sets `clipped: true` and shortens
  context to preserve the matching preview. Pass the block's `path`, the hit's
  `line` as `offset`, and `match_byte_offset` as `byte_offset` to `read` to
  resume at the match, or omit `byte_offset` to read the line from its start.
  If the path itself makes a page too large, retry with a shorter path.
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
reference, never the storage location, and `line` + `match_byte_offset` can be
passed to `read` on that reference. A stream that is binary or not UTF-8 text is reported in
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

## execute

`execute` requires Full. The OS user's access applies outside the launch
directory too. Every launch belongs to the [conversation](../usage/TOOLS.md#processes)
and starts one native program directly with exact literal `args` and no shell
parsing, quoting or expansion. To start a GUI, server or watcher without
waiting, set `wait_ms: 0`, then verify readiness. A process ID alone does not
establish readiness.

| Argument | Behavior |
| --- | --- |
| `executable` | Required. Absolute path, `cwd`-relative path, standalone `tmp:` path, or bare name found via `PATH`. |
| `args` | Optional array of literal strings passed directly to the program. Standalone `tmp:` words resolve to the session temporary area. |
| `cwd` | Optional working directory: workspace-relative, `tmp:`, or absolute (Full). |
| `env` | Optional object of string values merged into the child environment after removing registered provider credentials. |
| `wait_ms` | Optional nonnegative integer (default `10000`, i.e. 10 seconds). `0` returns at once. Waiting does not time out or end the process. |

Details:

- A bare executable name is found through `PATH`. On Windows, `PATH` entries
  are searched in order; a name without a dot is tried as `name.exe`, and a
  dotted name such as `python3.11` is tried as written before adding `.exe`.
  Windows batch files (`.cmd` and `.bat`) are rejected because Windows runs
  them through a shell that reinterprets the arguments.
- Stdin is closed immediately.
- Every `execute` call returns the unified process observation: `process_id`,
  `status`, `root_exit_code` when known, and `stdout`/`stderr` preview objects
  (`reference`, `stored_bytes`, `final`, `next`, `head`, plus `tail` and
  `omitted_bytes` when the output would exceed 8 KiB of preview text). Known credentials are masked
  before output is saved.
- Interrupting a default foreground wait (`wait_ms` omitted) stops the process
  and reports `status: "cancelled"`. Interrupting an explicit `wait_ms` wait
  returns `wait_cancelled: true` and leaves the process running.
- If the root exits while [supervised descendants](../usage/PLATFORMS.md) keep
  the boundary open half a second later, the waiting call returns
  `status: "running"` with `root_exit_code` when known. A root that exits without
  a code has `root_process.status: "exited"` and `root_process.exit_code: null`.
  Stopping the process or ending the conversation still terminates all
  supervised descendants.

## process

In Inspect only `list` and `poll` are available to the model. This does not
stop processes launched in Full.

| Action | Behavior |
| --- | --- |
| `list` | `processes` array with `process_id`, `status`, `root_exit_code` when known, `command` (up to 200 characters), `elapsed_seconds`, `stdout_reference` and `stderr_reference`. The oldest finished ones leave the list once the model has seen them; 32 are kept. |
| `poll` | Unified observation with unread output and current status for `process_id`. Optional `wait_ms`, default `0`. The wait ends early if the root process exits while descendants keep running. |
| `stop` | Stop the supervised process tree, waiting up to 10 seconds, and return the unified observation. If `status` is `stopping`, poll again. |

Statuses are `running`, `stopping`, `completed`, `cancelled` and `unknown`.
`unknown` means completion or cleanup could not be confirmed after start. An
empty output preview says nothing about readiness; check `status`.

Each observation previews up to 8 KiB of unread bytes per stream: all unread
bytes when they fit, or ~25% `head` and ~75% `tail` aligned to UTF-8 boundaries
with `omitted_bytes`. The complete saved stream always stays readable through
`read` and `search` via `reference` (`output:...`).

If the root exits while the boundary stays open for 500 ms and no waiting call
reported that fact, a separate root-exit notice joins the next accepted request.
It carries the root outcome and saved-output references without advancing output
cursors.

When no call is waiting for a process that ends, its outcome joins the session
state of the next accepted request, once: identity, status, exit code when known,
elapsed time, command, `stdout_file`, `stderr_file` and up to 1 KiB from the end of
each stream, credential-masked. It moves no output cursor, so `poll` still returns
everything unread. A `poll`, `stop` or `list` that reports the final status replaces
this delivery. An idle main conversation continues when a process ends by itself,
unless the turn was stopped or failed. Queued input takes priority, and the
resume picker and quit confirmation hold dispatch. The environment's `background_resume` is `automatic`
for idle continuation in the TUI and `none` for single prompts and collaborators,
whose answer ends the run even if a process ended while it was written.
Saved outcomes stay readable through `history:processes`, and resuming a saved
session does not restart processes.

## web

| Action | Behavior |
| --- | --- |
| `fetch` | Returns status, final URL, MIME type, size, a text preview and up to 100 links, with paths to the raw response (`tmp:web/`), the extracted text and the extracted links. Text extraction reads at most the first 4 MiB. |
| `download` | Saves the raw response and returns its path and metadata, without extraction. |
| `crawl` | Starts from `urls`, or continues a previous crawl with `crawl_id`. Returns up to 20 page summaries and a `manifest_path` (JSON lines) with every fetched page. `errors_count` counts failed pages and HTTP error responses in this call, including pages outside the preview. |

- `fetch` and `download` default to GET. Inspect permits only GET or HEAD
  without `body`. In Full a `body` without `method` selects POST. HEAD saves an
  empty file and returns `requested_url`, `final_url`, `status`, `bytes`, `path`
  and optional `mime`, without extraction.
- `headers` is an object of strings. Values must contain only printable ASCII
  or horizontal tabs; other characters are rejected before sending. `Host`
  comes from each request URL, not from `headers`.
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
- `fill` selects and replaces the value of an enabled, writable textarea or
  text input (`text`, `search`, `tel`, `url`, `email`, `password`) without
  per-character keyboard events. It does not first send an empty value.
  If the text exceeds the field's `maxlength`, `fill` rejects it before insertion
  rather than silently truncating it.
  Use `type` and `press` when verifying an editor, shortcuts or keyboard
  navigation. For example, after clicking cell A1,
  `{"action":"type","text":"first\nsecond\tthird"}` types `first`, presses
  Enter, types `second`, presses Tab, then types `third` wherever focus moved.
- A JavaScript dialog (`alert`, `confirm`, `prompt`, `beforeunload`) blocks its page.
  The action that meets one fails at once with its type and text, and later actions
  on that tab fail the same way while it remains open. Use `cdp` with
  `Page.handleJavaScriptDialog` and `params` such as `{"accept":true}`, or close it
  in a visible window. Before refusing a later action, Jecode refreshes pending
  dialog events through a browser-side command, so an external close also resumes
  the tab. A second dialog remains pending until it is answered in turn.
- `wait` waits for `selector`, `text` in the page, or `text` in the selected
  element, up to `timeout_ms` (default 15,000). On timeout it reports the
  elapsed time, tab, URL and whether the selector or the text was missing.
- `scroll` takes `delta_y` and optional `x` and `y`. `evaluate` runs a
  JavaScript `expression`. `cdp` sends a raw DevTools `method` with `params`.
- `screenshot` saves a PNG under `tmp:browser/` and returns a `reference`
  (`attachment:ID`) to a separate copy. The model sees the image
  on the next request. Pass the reference to `read` to view the same PNG again.
- `logs` pages through the tab's console, exception and network events, kept
  from Jecode's first connection to the tab (newest 1,000). `filter` is
  `default`, `console`, `errors`, `network` or `all`; `limit` defaults to 50
  (at most 200). Pass `next_cursor` as `cursor` to continue. `missed` counts
  evicted events and a `gap` entry marks a reconnection. A page can hold fewer
  entries than `limit`, even zero, while `more` is true.
- `close` closes a tab; `stop` ends the browser.
