# Architecture

Jecode is one Cargo package built from the Rust standard library and original
project code, with no external crates. The agent loop owns conversation state
and tool execution. The TUI, plain chat and single-prompt CLI consume the
agent's events; terminal rendering never runs inside the agent loop.

This page is for contributors. For user-facing behavior, follow the links to
the usage guides.

## Design decisions

Jecode aims to help a model finish a real task with less context, less
maintenance and fewer extra steps for the person using it. When those goals
conflict, compare the outcome on the same task. A smaller response that forces
another request, or a cache hit that repeats irrelevant instructions, may cost
more overall.

| Decision | Consequence for a change |
| --- | --- |
| Separate judgment from execution | The model chooses a strategy. Jecode enforces mode and input contracts, executes calls and reports evidence. A nonzero test exit is evidence, not a reason to end the turn. |
| Give each operation one owner | `list` discovers names, `search` locates text and `read` returns a range. Several independent reads use [scheduling](../reference/TOOL_REFERENCE.md#scheduling), not a second read API. |
| Keep display choices out of model requests | Trace rows come from recorded calls. Shortening a path on screen must not change the path used by a tool or saved in history. |
| Keep context useful and recoverable | Send applicable rules and skill descriptions separately. Load a procedure when needed. Compaction shortens the working context without replacing the original requests. |

Before adding a new path, identify a task the existing operations cannot
handle together. Test that case and one that already works. If an operation
is retired, check the remaining callers and saved data separately: removing
a command from an interface need not remove the underlying capability.

## Module map

Paths are relative to `src/`.

| Area | Modules |
| --- | --- |
| Entry and setup | `main.rs`, `cli/` (grammar, parser, help, completions), `bootstrap.rs`, `bootstrap/` (startup, piped input, JSON Lines), `setup/` |
| Run selection | `selection.rs`: provider, model, effort and mode choices shared by single runs, resume, plain chat and the TUI launch |
| Management commands | `manage/`: `settings`, `providers`, `models`, `sessions`, `skills` and `doctor`, over the same stores as the interfaces |
| Installation lifecycle | `install/`: provenance, registry metadata, gzip and tar reading, SHA-512, standalone and package-manager update and removal |
| Settings, credentials and effort | `config/`, `auth/accounts.rs`, `auth/openai/`, `auth/anthropic/`, `auth/landing.rs`, `effort.rs`, `identity.rs` |
| Agent loop, conversation and context | `agent.rs`, `agent/`, `conversation/`, `context.rs`, `context/`, `events.rs`, `events/` |
| Input during a turn | `inbox.rs`, `inbox/`, `input.rs`, `agent/input.rs` |
| Questions and plans | `ask.rs`, `ask/`, `todo.rs`, `todo/`, `agent/ask/`, `agent/todo/` |
| Collaborators | `collaboration/`, `agent/collaboration.rs`, `agent/continuation.rs` |
| Conversation mode | [Inspect and Full](../usage/MODES.md) limit each tool call, including delegated work. |
| Tools and their output | `tools/`, `file_change.rs`, `file_change/`, `output.rs`, `output/` |
| Command language and processes | `shell.rs`, `shell/`, `process.rs`, `process/`, `pty.rs`, `pty/` |
| File discovery and path filtering | `tools/discovery/`, `path_filter.rs`, `path_filter/` |
| Web and browser | `http.rs`, `http/`, `web/`, `browser/` |
| Personal skills | `skills.rs`, `skills/`, `agent/skills.rs` |
| Saved conversations | `sessions/`, `agent/persistence.rs` |
| Temporary working files | `scratch/`, `agent/temporary.rs` |
| Attachments, clipboard, copy and export | `attachments/`, `tools/attachment.rs`, `clipboard.rs`, `clipboard/`, `copy.rs`, `copy/`, `export.rs`, `export/` |
| Model backends | `backend/`, `backend/openrouter/`, `backend/openai/`, `backend/anthropic/` |
| Native adapters | `native.rs`, `native/`, `disk.rs`, `disk/` |
| Interfaces | `session.rs`, `session/`, `console.rs`, `tui/` |
| Shared utilities | `json.rs`, `cancel.rs`, `redact.rs`, `utf8.rs` |

## Request lifecycle

1. `bootstrap.rs` resolves configuration, the working directory and the
   interface. An interactive terminal on stdin and stdout selects the TUI; a
   prompt argument, piped stdin or `--plain` selects the line-based CLI.
2. Before recording a new request, the agent reads the `AGENTS.md` files of
   the launch directory and its enclosing directories, up to the user's home,
   from the filesystem alone. A file below the launch directory joins once
   the conversation names a path in its folder, through a file reference or a
   file tool call; the original messages record those paths, so resume and
   compaction keep the same scope. `.git`, `.tmp`, `node_modules`, `.venv`
   and `vendor` are never crossed. Each file keeps its directory scope and is
   read in full once per turn. The regular request context calculation
   includes instruction text. Collaborators use the same launch directory
   and discover scoped instructions from their own conversations.
3. The context layer projects the active conversation. The selected `Backend`
   translates that canonical transcript and the neutral tool catalog into its
   wire format and streams text, reasoning progress and tool calls back as agent
   events.
4. Tool calls execute only after the complete model response arrives. The agent
   saves the call boundary, runs the calls and records their results, then sends
   the next request. Queued user messages from the shared inbox join before that
   request.
5. Completion, cancellation or failure saves the conversation. The interface
   renders the outcome and keeps unsent input.

The harness supplies tools, context and history. It adds no completion gates,
repeated-command refusals or validation of model output.

### Tool scheduling

Up to four adjacent eligible reads run together automatically: `list`,
`search`, `read` (except `history:` and `skill:` references),
`process list` and `web fetch` or `download` using GET
or HEAD without a body.

The scheduler decodes arguments once per call during dispatch. The current
wave and at most one lookahead hold these values, not the entire response.
Events use a masked copy; the original call stays intact for provider replay.
Workers check the current conversation mode when they execute, not when the
scheduler looks ahead.

`agent/execution/scheduling.rs` keeps adjacent automatic and explicitly
parallel calls in separate groups. `execution: serial` forces order without
requiring success. `execution: after_success` depends on the entire previous
group or single call in the same response. A group can span several waves of
four workers. Plans, delegation, questions and `history:` or `skill:` reads
always run alone. No path-based independence is inferred.

`agent/execution/parallel.rs` runs both kinds of group. Automatic reads save
one checkpoint for the completed group, then publish results in source order.
Declared calls may have side effects, so the controller saves each receipt
before announcing its completion, without waiting for slower calls. Both
paths drain all started workers before another group starts and keep the
model's results in source order.

`execute_calls` combines the success returned by each wave without reading
back history. Skipped calls get a native `not_executed` receipt without a
started checkpoint. No dependency state crosses a model response. Archived
sequence receipts still supply Trace rows, changes, plan and skill history.

`conversation/outcome.rs` distinguishes confirmed operation success from a
provider error. A poll can successfully report a failed process. An unfinished
command cannot satisfy a dependency. Live execution and recovery build the same
tool messages. Declared calls checkpoint the error flag before masking can
hide result keys. Replay preserves existing flags.

Collaborators send the main conversation's cache key (`prompt_cache_key`,
OpenRouter `session_id`), since they share most of its request prefix.

### Streaming and persistence

Backends deliver text as deltas. The agent masks credentials incrementally,
even when a secret is split across deltas, and produces display and persistence
snapshots at terminal cadence. The first visible prefix is saved synchronously;
later partial snapshots use background autosave so the stream observer never
waits on disk. Completion and tool boundaries save synchronously.

The TUI worker keeps only the latest streaming snapshot, so transient indicators
never block on a full queue. Significant events use a bounded ordered queue with
cancellation-aware backpressure.

### File changes and Trace rows

`write` and `edit` capture a contextual change at execution time.
`file_change/` owns text alignment and serializable hunks, independently of the
terminal. A local `tool_change` event is saved beside the canonical tool result
and replayed to the TUI. It never reaches provider messages or context
estimates, and the model-facing result is unchanged. Capture is bounded: an
unavailable diff never rejects a valid write or edit. Local `turn_start` events
keep execution-turn grouping across queued follow-ups and resume.

The transcript groups adjacent operations in call order. The first item owns
the Trace row. Its bounded summary uses recorded targets and outcomes, with
priority for a nonzero exit. Presentation does not require the model to supply
labels or captions. The underlying calls remain separate for replay and export.
See [Tool activity](../usage/TOOL_ACTIVITY.md) for the user-visible result.

### Context and compaction

`context.rs` applies the **Auto-compact at** percentage to the usable input
budget, which can be smaller than the model's total window. The same budget
sets the meter denominator. ChatGPT starts with the account catalog maximum;
`agent/compaction.rs` learns the standard window as a ceiling after a rejection
in the extended range, then adapts downward on further rejections. Prompt
estimates calibrate from provider usage when it is available.

Between compactions every request only appends to the previous one: the system
message, the archived-request message and the summary when there is one, then
the original messages from the context boundary, with runtime state and
continuation notes anchored where they were first sent. A continuation stays
outside the source transcript and does not replace the latest runtime state.
Native reasoning and signed thinking replay unchanged,
so providers can reuse the whole earlier request as a cached prefix.

There is one reduction. When the estimate of the next request reaches the
budget, or a provider rejects a request as too large, `agent/compaction.rs`
asks the same model, through `agent/summary.rs`, for a plain-text handoff
targeting at most 16 KiB that folds in the previous summary. Proactive
compaction first appends the request to the conversation's own request, with
its tool definitions and selected effort, allowing the provider to reuse a
cached prefix (`Purpose::CachedSummary`). If that request leaves no room, fails
on context or length, or returns tool calls or no text, and for forced compaction,
the transcript is folded into the previous summary in chronological portions,
without tools and at medium effort when supported; large tool results in those
portions are shortened to previews that name their `history:N` original. A
verbatim tail of recent messages is kept within a quarter of the input budget;
a tool call and all its results stay on the same side of that boundary. Failed
compaction leaves the previous context in place. Compaction rewrites the
request prefix once; requests append again from there. Each response records
the context boundary it was generated after; retained responses from an
earlier window replay without their signed thinking, which was bound to the
replaced prefix, while the archived transcript keeps every block.

Saved context from an earlier format, including the model-free records of
0.4.5, is not migrated: the session reader rejects it and leaves the file
unchanged.

`context/view.rs` builds a stable archived-request prefix at each compaction,
keeping the first and the latest user requests within its byte budget.
`agent/history.rs` exposes original messages to the model through
`read history:N`.

The executable embeds the static sections in `agent/prompts/`. The main agent
gets the user-facing persona; collaborators get assignment and reporting rules
instead. Inspect gets analysis guidance. Full adds file and process guidance,
including the applicable continuation policy and, when available, browser
instructions. Only the TUI receives live alert guidance. Selection uses the
current mode and the conversation's original browser flag, not task text.

`agent/prompts.rs` assembles each prefix once. The request uses its UTF-8 byte
length for the cache boundary, before the environment JSON. New conversations
archive their initial role, mode and continuation policy. Changing mode or
resuming in another frontend selects the current instructions without editing
history.

Project instructions, the personal skill catalog and session state advance
independently (`context/state.rs`). The agent appends only changed sources, in
that order, and anchors them only after the provider accepts the request.
Each snapshot replaces its own source in full. An empty source is silent until
it needs to withdraw a previous one. Plans and process notices do not resend
instructions. Continuations supersede none of these sources.

Saved entries retain their original position and text. A joint instruction
snapshot already in history covers both sources; it is replayed verbatim,
not split on user content. The next request establishes separate snapshots.
Compaction keeps a record outside the window for each source no longer
visible, so even a withdrawal can override stale summary text. This includes
sources first seen by an accepted in-place summary: they still need a snapshot
on the next conversation request. Snapshots still visible keep their positions
and are not appended again.

Each request attempt records its operation, resolved effort, timing and the
usage counters the provider reported, including separate five-minute and one-hour
cache writes when available. Missing breakdowns stay unknown. Portion summaries
prefer medium effort and fall back to the provider default when unavailable.
A cached summary uses the selected effort.

### Input and processes

The TUI and agent share a locked inbox. Accepting a follow-up into the active
turn and removing it from the saved queue happen in one save. Local commands
wait until the interface is idle.

`process::start_logged_input` creates a command handle; `Started::supervise` owns
its timeout, cancellation, output and cleanup. `Started::watch` carries the root
process's own exit (`process/root.rs`) while the boundary stays open: Windows from
the supervisor's root report, Unix when the root has exited but its output is still
held open. Supervision and cleanup never depend on it; the registry copies it into
the entry's state, where it ends a waiting call after a short settle and appears in
status, final results and completion reports (`tools/processes/root.rs`).
After a 500 ms settling period, an unreported root exit also has its own sequenced
notice. Tool results and accepted request state acknowledge it independently of the
final completion. Root notices and final completions share one sequence. Interfaces,
request snapshots and checkpoints read both in one atomic scan and retain that order;
each interface's cursor stays independent of delivery to the model. Separate
`process_root_exited` records keep both outcomes recoverable without replaying
commands; idle continuation uses the existing process-resume policy. The Watch state
and listener registration share one lock, and callbacks run after releasing it.

Every `bash` and `exec` launch, including interactive `exec`, has an
entry in the conversation's `tools/processes.rs` registry, with a monitor thread and
a stop token; the launching call only waits for it. `/process` observes the registry
through a weak handle with its own output cursors, so it cannot keep a process
alive. Starting a new conversation, successfully switching conversations,
deleting the live session or dropping the agent stops and joins registered
processes. Turn completion, model or mode changes and compaction do not.

Interactive non-TTY commands observe both saved streams after credential
masking. An idle observer tracks line boundaries without retaining the text.
The TUI consumes bounded batches independently of process notices and model
output cursors. Adjacent batches share a receipt ID; the first snapshot, a
checkpoint at most every 30 seconds and the end of the group go to the
append-only journal. Replay updates the original row, not the model history.

[Legacy launch records](../reference/FILES.md#locks) are separate from that
registry. Only the user's `/process` controls expose active legacy guardians,
not the model's `process` tool. Exit leaves those groups running. Session
deletion validates the records, requests a stop through each guardian and
checks the files again after the guardians release their locks.

A terminal transition is reported exactly once under the entry's state lock. A
process ending while a call waits belongs to that call's result, because the call
stays counted until it reports. Any other ending is numbered as a `Completion`, read
only after supervision returned and the saved streams are final. Numbers are taken
under the list lock a reader holds across its scan, so an interface's cursor never
passes a number it has not seen; the lock order is list, then entry state.
`tools/processes/lifecycle.rs` keeps delivery to the model separate from each
interface's own cursor: the agent adds pending completions to the session state of
the next request and commits them when the provider accepts it and the sink has shown
them, so a rejected request sends them again and an accepted one never does. They end
the state's text as a section that is shown once, so later state comparisons ignore
them; a portion summary reads that section from any state leaving the window.
`save_session` records outcomes no request has carried yet, and the TUI saves each one
as it appears; both deduplicate by event type and process ID.
Each receipt records whether it appeared inside a turn, so restoring an idle
completion keeps it outside the preceding turn even when the agent saved
it before the interface observed it.
`Agent::continue_processes` resumes an idle conversation; only the interface decides
when, through `can_continue_processes` and its own record of an explicit stop. The
same check decides whether a turn continues past a final answer, so single prompts and
collaborators end with theirs.
The model receives `background_resume: automatic` in the TUI, `on_input` with the
plain chat's blocking line reader, and `none` in single prompts and collaborators.
Failed or explicitly stopped turns hold continuation until another model prompt;
local process inspection does not restart them.

## Questions and plans

`ask::Observer` connects the terminal's question surface to the main worker
without putting rendering in the agent loop. A `user_question` journal event
names the original tool call, and submitting or dismissing appends a durable
`user_answer` before the waiting worker consumes it. Collaborators and headless
runs receive an unavailable result.

For `todo_list`, `set` replaces the plan and `update` changes existing tasks by ID.
Each successful write records the full plan at the next revision in its tool
result. No replay of partial changes or second persisted copy is needed.
`todo::latest` pairs results with their assistant batch so reused provider call
IDs cannot select an unrelated result. The request environment projects the
current plan from original history, including after compaction.

User contract: [Questions and plans](../usage/QUESTIONS_AND_PLANS.md).

## Collaborating agents

The main loop intercepts the `agent` tool. `collaboration::Observer` owns live
records, append-only receipts and worker handles. Each collaborator runs an
ordinary `Agent` on its own thread with an independent backend, tool resources,
input queue and saved conversation. It receives focused instructions instead of
the parent conversation, and keeps the model and effort it was created
with. Collaborator tool catalogs omit `agent` and `ask_user`. Dispatch
rejects delegation from a collaborator independently of the provider.

Assignment updates are versioned and delivered through the input queue at model
boundaries. Sent and received receipts are separate. Review is recorded
explicitly by the main agent against the latest `report_version`. With
`close: true`, the assignment closes after review. A textual completion never
changes collaborator state.

Receipts append to the parent session even while the main model is idle. Each
receipt records where it belongs (`collaboration/placement.rs`): the `work` label
of the agent call that wrote it, and whether a turn or call was running. The TUI
places receipts from those facts, not from arrival time, so live and resumed
views match. A new return while the main agent is idle starts
`Agent::continue_collaboration` without a synthetic user message; queued input
wins, and an explicit stop suppresses the continuation.

All collaborators work directly in the same project, without file reservations
or a Git requirement. Reports distinguish files named by the collaborator
(`reported_files`), files with recorded edits (`recorded_edits`) and summaries of
observed commands (`executed_checks`). The `diff` action reads recorded edit
history, which can be incomplete or out of date.

The parent session's `collaboration/` folder holds retained `parent-N.json`
records and `child-home`. Child sessions use the same session layout inside
`child-home`, so the conversation picker cannot open them as main sessions;
they share the parent project's attachment pool. Running work interrupted by
a crash restores as `unknown` and is never replayed.

User contract: [Collaborating agents](../usage/COLLABORATION.md).

## Session storage

`sessions/` stores conversations in buckets derived from the canonical project
directory, and loading validates the directory recorded in the journal.
`sessions/layout.rs` names the tree; `Store` builds every session-owned path:

```text
<home>/sessions/<project-hash>/
  attachments/            shared by the project's sessions and their collaborators
  <session-id>/
    session.jsonl         journal; recovery copies sit beside it
    session.lock          exclusive writer lease, never removed
    summary.json          listing cache
    outputs/              complete command output (output::Store)
    tmp/                  temporary area (scratch::Area), bounded by the home
    collaboration/        retained records and child-home
```

A folder is a saved conversation only when it holds `session.jsonl`; folders
created by a fresh session's temporary area or outputs, retained collaborator
data and inert locks are not listed. Files of the earlier flat layout are
reported as unsupported, refused by direct operations and left unchanged.
Exclusive writer leases prevent two processes from updating the same session.
Summary caches speed up listing without replacing journal validation. They hold
preview text, creation and update timestamps and the prompt count. Short codes
are computed from the current folder's journal IDs, not stored in the cache.
Only full IDs address storage and provider sessions.

Deletion (`sessions/delete.rs`) inspects the folders from the home down to the
session, every sidecar and the owned `outputs/` and `tmp/` trees before it
removes anything. It saves and verifies a retained-collaboration record first,
removes the journal last and keeps the lock, the `collaboration/` folder and any
unrecognized entry, which the report names. Attachment collection reads every
session journal, recovery file, retained record and child journal, including
files of the earlier layout, before removing anything; `outputs/`, `tmp/` and
private project copies left by older versions are not records. Jecode neither
manages nor removes those copies.

Session files are `session.jsonl` journals in the `jecode.session.journal`
format, version 4, carrying session state version 2. Other versions are
rejected and their files left unchanged. Each synced, newline-terminated transaction appends messages
and events with any changed metadata and input. Streaming text uses UTF-8-safe
prefix and suffix updates. The journal calls these saves checkpoints.

Parallel tool batches record call IDs in `pending.reads` or `pending.batch` and
save each completed result, timing and optional diff in `pending.completed`
before the interface shows it. When the batch ends, canonical results are
inserted in source order in one save. Recovery keeps saved completions, marks
started calls without a saved outcome as unknown, marks unstarted calls as not
executed and never replays a call.

| Condition | Recovery |
| --- | --- |
| Failed append | Roll back to the last acknowledged length; require reopening if rollback fails. |
| Torn final transaction | Preserve the incomplete bytes separately and recover the previous complete save. |
| Corrupt complete transaction | Report the error and leave the file unchanged. |
| Earlier format | Report it as unsupported and leave the file unchanged. |
| Earlier flat layout | Report it as an unsupported layout; refuse resume and deletion; leave its files unchanged. |

An attachment draft created before any model was selected stores a null
`model`. Builds that require a model string cannot open such drafts.

User contract: [Saved conversations](../usage/SESSIONS.md).

## Native boundaries

Rust launches owned native adapters through `std::process::Command`. The
adapters are compiled during the Cargo build (`build.rs`), embedded in the
executable and extracted to the Jecode home's `cache/native/` directory on
first use.
They call OS APIs directly; the Rust code uses no `unsafe` and no FFI.

| Boundary | Implementation |
| --- | --- |
| Windows processes | A C# supervisor creates commands inside Win32 Job Objects and reports completion through a private named pipe once the job is empty. When the root process exits first, the same pipe first carries its exit code and the job's remaining process IDs and image names, again whenever they change. Console hosts are left out of that count, so a job holding only them reports no root exit. A separate stop channel keeps cancellation independent of blocking reads. |
| Unix processes | A C guardian owns a process group, watches a private owner pipe and cleans up descendants on cancellation, timeout or owner loss. Commands with supplied stdin use one extra relay process to forward the private FIFO into an anonymous pipe; reopening `/dev/stdin` then preserves data and EOF. The relay shares the command's process group and holds no owner-control or capture pipe. |
| HTTPS and cryptography | Windows uses WinHTTP and .NET cryptography; Linux uses sockets with the system libssl and libcrypto. Request bodies and tokens travel to the adapter on stdin, never in arguments or files. On Windows, account cryptography and owner-only ACL changes share one helper per process, which exits after 10 idle seconds. Requests support cancellation and a 15-second I/O deadline; an interrupted request discards the helper before another can use it. The HTTP adapter stays alive between requests, one process per request in flight, so all HTTP traffic skips process startup and reuses open connections; it exits after 5 idle minutes or with Jecode, and cancellation discards it. WinHTTP manages its connections; Linux uses an owned HTTP parser and a cache of up to four connections, checked before reuse. Linux uses system OpenSSL for TLS, including certificate and hostname checks. Only GET and HEAD may be resent transparently after a reused connection fails before response headers; POST failures are returned to the caller because the server may already have applied them. OpenAI conversations use one more adapter in socket mode: WinHTTP on Windows and `native/linux_http_socket.h` on Linux. |
| Terminal input | Windows reads `CONIN$` through a C# adapter; Unix uses `termios` and `/dev/tty` with a guardian that restores terminal modes. |
| Clipboard and images | Windows PowerShell on Windows and WSL, or the X11/Wayland and GdkPixbuf adapter on Linux desktops; see [Attachments](../usage/ATTACHMENTS.md#platform-requirements). |

Guardians stop owned descendants on cancellation, timeout or owner loss. On
Linux, descendants that start a new session leave that cleanup boundary. Losing
the owner and guardian at the same time can prevent terminal restoration.

The TUI uses the alternate screen, changed-row painting and 24-bit color, or the
256-color palette on a Unix terminal that does not declare 24-bit support. On
Windows frames use `CONOUT$` to avoid the small writes made by standard output
to a console. This reduces ConPTY frame delays; it does not bypass the host's
own rendering or frame pacing. The terminal adapter selects UTF-8 output.
`--plain` bypasses the terminal adapter entirely. Native fixtures and host
checks are in [Development and testing](TESTING.md#native-terminal-fixtures).

### Interactive terminal bridge

`exec` with `tty: true` starts an owned native bridge. On Windows it uses ConPTY
and current-user named pipes, and checks the opened pipe against the launched
bridge's process ID before sending input. On Linux it uses a POSIX PTY
and private Unix-domain sockets. Input and control use separate connections, so
input backpressure cannot block a resize or an interrupt. Terminal output
combines stdout and stderr and is saved like other command output.

On Unix, interrupts pass through the terminal line discipline. The `VINTR`
character produces a signal only while `ISIG` is enabled; otherwise the
application reads a literal ETX byte. `NOFLSH` preserves pending input; when
flushing is on, older input still in transit is discarded while later input is
kept. Without a foreground process group, an interrupt is a no-op.

The bridges are built during the Cargo build: with the system .NET compiler on
Windows and with `cc` on Linux (override with `CC`; cross builds need
`CC_<target>` or `TARGET_CC`). Debug builds treat C compiler warnings as errors.
Linux cleans up interactive job-control groups through `/proc`.

## Provider transport

`backend/` owns the inference contract: streamed text, flat tool calls, typed
usage including cached tokens, context limits, progress and failures. The agent
keeps its transcript, runs tools, compacts and saves without importing any
provider type. `conversation/` keeps portable message fields and tags native
extras (reasoning items, signed thinking, opaque output items) with the backend,
model and account that produced them. Only the matching adapter receives those
extras later; another backend gets portable history.

`auth/` holds account identity and credentials; `backend::Services` exposes
catalogs and credential checks to setup and the TUI. Shared
redaction sources mask rotated tokens in tools, output readers and persistence
handles that already exist. Native helpers and tool subprocesses lose the
credential environment variables of every available backend before launch.

| Adapter | Route | Reference |
| --- | --- | --- |
| `backend/openrouter/` | OpenRouter chat completions with an API key and PDF parsing | [OpenRouter backend](OPENROUTER.md) |
| `backend/openai/` | Stateless Responses requests with an API key (`openai-api`) or ChatGPT account (`openai`) | [OpenAI backend](OPENAI.md) |
| `backend/anthropic/` | Streamed Messages requests with an API key (`anthropic-api`) or Claude compatibility account (`anthropic`) | [Anthropic backend](ANTHROPIC.md) |

Caching follows each provider's model. Anthropic requests cache the built-in
prompt, shared by every conversation, for one hour on its own breakpoint, and
mark recent durable user-message boundaries. Through OpenRouter, requests to
models that accept explicit cache markers (`backend/openrouter/cache.rs`) mark
up to four recent durable user or tool-batch boundaries. The saved **Cache retention** setting
(`backend/retention.rs`) reaches adapters as a request-only field of the system
message, read at every request, so Claude breakpoints on Anthropic and
OpenRouter take the provider's five-minute TTL by default, or one hour when that
is chosen. The ChatGPT route
relies on implicit caching with a stable per-conversation key. Reported cache
reads and writes stay separate from charged cost.

OpenRouter handles endpoint selection and fallback. The adapter sends the
conversation ID for cache affinity, including on collaborator requests, and
uses response metadata for the serving provider and charged cost.

`agent/backend_tests.rs` drives two synthetic backends with different wire
layouts through tool execution, compaction, save, resume and a failed switch.
All three adapters have loopback fixtures for their HTTP and streaming paths.
