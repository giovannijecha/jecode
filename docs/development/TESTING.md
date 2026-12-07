# Development and testing

Run every command on this page from the repository root. `rust-toolchain.toml`
pins Rust and Cargo 1.100.1, so `rustup` selects them automatically. The build
prerequisites for each platform are listed in
[Installation](../usage/INSTALLATION.md#build-prerequisites).

## Windows toolchain

The pinned toolchain uses your default host. With the MSVC host, the Visual C++
linker must be on `PATH`. To use the GNU LLVM toolchain and its bundled linker
instead, run this once per PowerShell session:

```powershell
rustup toolchain install 1.100.1-x86_64-pc-windows-gnullvm --component rust-mingw --component rustfmt --component clippy --no-self-update
$env:RUSTUP_TOOLCHAIN = '1.100.1-x86_64-pc-windows-gnullvm'
$sysroot = rustc --print sysroot
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = "$sysroot\lib\rustlib\x86_64-pc-windows-gnullvm\bin\rust-lld.exe"
```

CI uses this toolchain on Windows.

## Normal checks

```text
cargo build --locked --offline
cargo fmt --all -- --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline
```

CI and release preparation run the complete suite with `-- --test-threads=4`
to bound concurrent native processes. Use the same option for a matching local
run. Individual native terminal fixtures retain `--test-threads=1`.

On WSL, use a checkout on a native Linux filesystem. Parallel tests on `/mnt/c`
have intermittently failed to open existing files; the cause is not established.
Remove `/mnt/` entries from `PATH` before running the suite with confinement
required, so the Linux runtime probes pick up Linux executables.

All four must succeed before a change is delivered. The test suite uses original
Rust fixtures, synthetic credentials, isolated directories under `target` and
loopback HTTP. It exercises the native HTTP adapter and process boundaries
without contacting a provider or reading your configuration.

After a cohesive group of Rust edits, run `cargo fmt --all` before the final
format check. Keep `--check` in verification so later unformatted edits still
fail visibly.

Choose focused checks from the behavior being changed. Trace inputs through
their consumers, including saved state and tool access where relevant, and
exercise the changed transition or failure case. A passing existing suite does
not establish behavior that no check exercises. Keep the implemented outcome,
executed checks and remaining limits distinct in the delivery report.

Ignored tests run only when named explicitly; a normal run says nothing about
them. They are the native terminal fixtures, live-provider checks, manual smoke
tests and measurements described below.

## Focused checks

Pass a test-name filter after the Cargo options:

```text
cargo test --locked --offline tools::files
cargo test --locked --offline tools::discovery
cargo test --locked --offline agent::backend_tests::
```

Check the reported count: a command that matched no tests verified nothing. Use
`cargo test --locked --offline -- --list` to see available names, and add
`--ignored` to list the opt-in tests.

| Area | Where the tests are |
| --- | --- |
| Agent loop, context and backends | `agent::backend_tests` drives two synthetic protocols through tools, compaction, save and resume. `backend::openrouter`, `backend::openai` and `backend::anthropic` use loopback servers for their adapters. |
| Accounts | `auth::openai`, `auth::anthropic`, `auth::accounts`. |
| MCP | `mcp::` covers protocol, storage and OAuth with isolated loopback servers; `agent::mcp_tests` checks model-to-server dispatch, session reuse and redaction; `tui::mcp::` covers native panels and async configuration. |
| LSP | `lsp::` uses an original child-process server for framing, synchronization, capabilities and lifecycle. `agent::lsp_tests` covers model dispatch at all local permission levels; `process::duplex` covers persistent I/O and descendant cleanup. `tui::lsp` and card tests cover the LSP panels and cards. |
| Routing | `agent::routing_tests`, `backend::openrouter`. |
| Tool scheduling | `agent::execution::scheduling`, `agent::execution::declared`, `sessions::tool_batch_tests`. |
| Files and discovery | `tools::discovery`, `path_filter`, `agent::discovery_tests`; `tui::references` covers the `$` and `@` sheets, the file browser and reference text. |
| Processes and terminals | `tools::processes` (lifecycle, yielding, completions), `agent::process_delivery_tests` (delivery and idle continuation), `session::processes`, `tui::processes`, `tools::exec`, `tools::interactive`, `process`. |
| Collaboration | `agent::collaboration`, `collaboration::workspace`, `session::agents`, `tui::agents`. |
| Sessions and attachments | `sessions`, `attachments`. |
| Conversation Goals | `agent::goal`, `agent::compaction::persistence_tests`, `bootstrap::single::goal_tests`, `session::goal_tests`, `tui::goals`, and the Windows ConPTY `native_windows_goal_flow` fixture. |
| Command line | `cli::` parses grammar, help, literal prompts and invalid input; `selection::` covers run-option precedence on new and resumed conversations; `bootstrap::` covers prompt-and-stdin composition and JSON Lines; `manage::` covers settings, providers, sessions, skills, MCP and LSP commands with isolated homes. `tests/cli.rs` runs the built executable for exit codes, stream separation and read-only commands. |
| Installation lifecycle | `install::` covers provenance, registry metadata, gzip, tar, SHA-512, staged replacement, failure recovery and owned-file removal. |
| TUI | State, layout and VT screen tests under `tui`, plus the native terminal fixture for your platform. |
| Browser | `browser` uses loopback DevTools fixtures; installed-browser checks are below. |

Keep credentials, logs, screenshots and temporary drivers out of tracked files;
use the ignored `.tmp/` or `target` directories.

For session-title shutdown, run `cargo test --locked --offline agent::naming_tests`
and `cargo test --locked --offline bootstrap::single`. The first uses gated,
original backends for late replies, partial or missing usage, provider and
storage errors, panic, cancellation and session disposal. They also check
redaction in memory, failed resume of an unselected draft, transition retries
and the final save after interactive title cleanup. The second runs the
one-shot entry path in an owned subprocess with piped stdin, JSON and plain
output, and native HTTP against a loopback fixture. It holds the title reply
until the main answer is observed, then checks the saved attempt and released
lease after process exit. It reads no personal configuration and contacts no
provider. The private ignored child runs through its parent test in the normal
suite.

For a real-task study, capture the delivered files and journal before repairs;
see [Real-task evidence](PERFORMANCE.md#real-task-evidence).

### Reproduce a failed task check

Use the public task contract and replay the delivered code in a disposable
workspace. Vary one part of the input at a time. Check both the result and
persisted side effects. In each transcript, find the contract read, the
implementation choice, and the input and result of the agent's local test.

For a lead intake task, seed the CRM ledger with two valid website leads in
reverse timestamp order. Seed the incomplete ledger with a distinct website
lead, a lead sharing the first CRM lead's identity, and a lead with the exact
source `" Partner Desk "`. Submit the first CRM lead again. The website group
should contain the two CRM records in ledger order followed by the distinct
incomplete record. Check the exact custom key, the default groups, and the
saved objects, including `missingFields` on incomplete entries.

| Change to the saved source view | What to check |
| --- | --- |
| Move a complete record to the wrong group, duplicate it, or reverse the website array. | The rebuilt view follows ledger order, gives CRM records precedence for shared identities, and preserves the quarantine history. |
| Replace a group with an array holding a partial record such as `{"email":"old@example.com","source":"website"}`. | If the saved view accepts arrays of objects, expect silent repair. Compare the projected output and any quarantine record separately. |
| Use invalid JSON, a non-array group, or a null entry. | The view is rebuilt and the malformed input is recorded in the quarantine history and reconciliation output. |

Change only the suspected validator in a copy and rerun the same cases,
including the malformed controls. A public example can establish why a specific
input fails. Attributing the official failure to that mechanism requires the
original failing input or equivalent verifier diagnostics. Compare the evidence
across harnesses before proposing a harness change.

### Reproduce a flight-planning boundary

Use a synthetic round trip with refueling at the delivery stop and fixed flight
times of 100 and 40 minutes. Set cruise flow to 60 gal/h, holding flow to
42 gal/h and reserve duration to 45 minutes. The outbound leg burns 100 gal,
the planning reserve is 31.5 gal and the minimum landing fuel is 20 gal.

Use an operating empty weight of 4,756 lb, a fuel density of 6 lb/gal, a fuel
capacity of 420 gal and weight limits of 8,600 lb at takeoff and 8,500 lb at
landing. Check each weight limit independently with fixed loads. With 3,064 lb
of cargo and a 90 gal burn, increasing departure fuel from 130 to 131 gal
raises takeoff weight from 8,600 to 8,606 lb. With 3,066 lb of cargo and 120 gal
of departure fuel, decreasing the burn from 7 to 6 gal raises landing weight
from 8,500 to 8,506 lb. In each pair, the other limit still passes.

Return to the 100 gal outbound burn. A full reserve requires 131.5 gal at
departure. Vary the cargo and compare the full-reserve load with the weight cap.

| Outbound cargo (lb) | Takeoff fuel cap (gal) | Arrival fuel at the cap (gal) |
| ---: | ---: | ---: |
| 3,044 | 133.33 | 33.33 |
| 3,064 | 130 | 30 |
| 3,124 | 120 | 20 |
| 3,130 | 119 | 19 |

A hard reserve permits only the first row. A policy that reduces fuel to the
weight cap and accepts arrivals at or above 20 gal permits the first three.
Record whether the contract specifies which policy applies where they disagree.

Use the feasible 3,044 lb case to vary turnaround at the delivery stop from 0
to 25 minutes. Airborne time stays at 140 minutes. Elapsed time increases from
140 to 165 minutes. Check the assigned meaning of `total_time_min` and any
separate elapsed-time field. Compare the saved user task, harness instructions
and tool results across attempts, and record which request details were captured.

## Documentation checks

The normal suite checks inline Markdown links and heading anchors in the root,
`.github/`, `npm/` and `docs/` pages, including `blob/main/` links to this
repository, and verifies that the documentation index covers every public page.
To run only this check:

```text
cargo test --locked --offline --test documentation
```

Keep user guides in `docs/usage/`, lookup pages in `docs/reference/`, contributor
procedures in `docs/development/`, account-dependent operations in
`docs/maintainers/`, and dated evidence in `docs/reports/`. Update
[the index](../README.md) and inbound links when moving a page.

## Installation lifecycle checks

The CI matrix runs the built release executable against a loopback registry:

```text
node tools/npm/native-lifecycle.mjs target/release/jecode
```

On Windows, use `target/release/jecode.exe`. The fixture uses isolated standalone
roots and a small, locally compiled next-version executable. It verifies update
checking, integrity and version failures, successful replacement, deferred
cleanup, and removal while preserving unrelated files and the Jecode home.
On Windows it first verifies that the disposable bin is absent from the user
PATH, then confirms that the registry value and type remain unchanged.

The normal suite covers update and removal with synthetic installations under
`target`. Two opt-in checks reach outside it:

```text
cargo test --locked --offline install::registry::tests::live_published_release_verifies_and_extracts -- --exact --ignored --nocapture
cargo test --locked --offline install::system::tests::registry_path_removal_keeps_the_value_kind_and_other_entries -- --exact --ignored --nocapture
```

The first downloads the published npm release, checks its `sha512` integrity,
inflates it and matches the executable to the release manifest. It installs
nothing. The second, Windows only, writes a disposable key under
`HKCU\Software\JecodeTest-<pid>` to check the user `PATH` edit, then deletes it;
it never touches the real `Environment` key.

To exercise `jecode update` and `jecode uninstall` end to end, use disposable
installations only:

- **Standalone.** Install a build with `INSTALL.ps1 -InstallRoot <temp> -NoPath`
  or `INSTALL.sh <temp>`. Serve npm-shaped release tarballs from a loopback
  registry and set `JECODE_UPDATE_REGISTRY` to it. A release whose executable
  prints `jecode <version> (...)` for `--version` updates; a corrupted digest or
  a wrong version must leave the installed executable unchanged.
- **npm.** Follow the isolation in `tools/npm/lifecycle.mjs`: a temporary
  prefix, cache, user and global npm configuration, `HOME`, `USERPROFILE`,
  `APPDATA`, `LOCALAPPDATA` and `JECODE_HOME`, with `npm_config_registry`
  pointing at the loopback registry. Run npm as `node npm-cli.js` beside the
  chosen Node.js, with any version manager's directories removed from `PATH`:
  Volta intercepts global npm commands and ignores `npm_config_prefix`. Then run
  the installed `jecode update` and `jecode uninstall --yes` through npm's own
  command shim.

Never run these against your own installations, `PATH` or Jecode home.

## Offline long-context checks

[Context checks](CONTEXT_CHECKS.md) describes one opt-in, provider-free probe:
read-only replay of the saves in current-format session journals. It validates
context serialization and projection before spending live model calls. It does
not establish model quality, provider cache behavior or ten-hour live
performance.

## Persistent application launch fixtures

The normal suite tests persistent launch refusals and ordinary managed-process
cleanup. The Windows successful-launch, early-exit, cancellation and nested-job
integration fixtures require a host that permits independent process creation.
They are opt-in because a harness or CI launcher can correctly forbid breakaway
from its own Job Object. Run them from a permitting Windows host:

```text
cargo test --locked --offline tools::launch::tests -- --ignored --nocapture --test-threads=1
```

Check the reported test count. The fixtures use disposable original programs,
bounded heartbeats and stop markers; they need no real desktop application or
user data. Unix launch fixtures run in the normal suite. A refusal inside a
restrictive Windows host is the expected production behavior, not evidence that
the successful-launch path ran.

## Native terminal fixtures

These drive the real renderer through a pseudo-terminal and check input,
resize, quitting and terminal restoration after normal exit and owner loss,
including the `Jecode` window title and the previous title afterwards on Windows,
and balanced title save/set/restore sequences on Unix. CI
runs the fixtures for each platform. Run them after the normal suite, one at a time;
running them concurrently with other suites can exceed their wait limits.
Windows screen snapshots compile the owned C# probe once per fixture, then run
the executable directly. Repeated snapshots keep the same native cell and mode
assertions without repeatedly starting PowerShell and its compiler. Timeout
diagnostics retain the end of the terminal output so child failures stay visible.

The title cases cover empty, long and custom Windows titles, adapter loss and a
title changed during a session. Unix checks include a stopped guardian with an
enclosing title stack and a `WT_SESSION` host, which must emit no title commands.
PTY output proves the emitted protocol, not a host's support for it. Unix title
restoration needs the host's title stack; identified Windows Terminal sessions
leave the title unchanged because that host does not implement the stack.

The Windows fullscreen fixture also reads Ask answer rows back from the native
console at 40- and 80-column layouts in both palettes. It checks the shared
`○`/`◉` marks, cursor and label spacing across multiple selections, deselection
and typed Other answers, reusing the renderer between frames to catch stale cells.
It reads `/todo` back the same way: `◉` only for done tasks and `○` for every
other state, one space before aligned titles and aligned state words, through
successive state changes, retitled and removed tasks, and the empty states.
The same renderer then paints the Ask step row through answering, moving back,
clearing an answer and reopening, checking that `◉` marks only answered titles
other than the current one, followed by one space and never cut from its title,
and Markdown task lists whose `○`/`◉` items change state and shrink. The emitted
VT also checks the step mark's `ACCENT` and the task marks' `GOOD`/`MUTED` inks
in both palettes. These are fixed 40- and 80-column layouts in an 80-column
native console, not a 40-column console resize or a font rasterization check.

The Windows active-history Esc fixture resumes 300 turns with compact saved tool
outputs, keeping the request below the loopback server's 8 MiB body limit. It
checks transcript rebuilding and cancellation; compaction uses separate fixtures.

```text
cargo test --locked --offline tui::terminal::windows::native_tests::native_windows_fullscreen_controls_and_terminal_lifetime -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::windows::native_tests::native_direct_input::native_windows_direct_input -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::windows::native_tests::native_lsp::native_windows_lsp_panels -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::windows::native_tests::native_processes::native_windows_process_panels -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::windows::native_tests::native_references::native_windows_reference_sheets -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::windows::native_tests::native_active_history::native_windows_escape_during_active_long_history -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::unix::native_tests::native_linux_tui_controls_and_terminal_lifetime -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::unix::native_tests::native_macos_tui_controls_and_terminal_lifetime -- --exact --ignored --nocapture --test-threads=1
```

The Windows fixtures need Windows 10 or later with ConPTY; the Linux fixture needs the
util-linux `script` tool; the macOS fixture needs the system `script` and `tty`
utilities. Do not run the private `native_pty_fixture` child directly. Other
Windows fixtures cover permission requests
(`native_tests::native_permissions::native_windows_permissions`) and the inks chosen
on light terminals, with no background painted (`native_tests::native_background::`). The fullscreen
fixture also paints tool cards through the console, including multi-file edits
and the steps of one `steps` call. Its badge matrix checks the renamed tool
labels at 40 and 80 columns in both palettes and running, finished, failed and
stopped states. It verifies eight-cell background runs in the emitted VT and
reads the displayed text back from the native console.

The WORK matrix fixture paints complete synthetic transcripts through the same
renderer at 40, 44, 80 and 120 logical columns, in both palettes. It probes every
page in a physical 120-column console and checks that cells outside owned
surfaces keep the terminal background. Set `JECODE_WORK_INPUT` to an absolute
JSON fixture path; `src/tui/specimen/work_catalog.rs` defines the case schema
(`cols`, `light`, `active`, `expanded`, and message/tool `items`). The local
design comparison prepares matching inputs and checks styled cells before
running this fixture:

```text
node .design/CHECK_WORK.cjs --native
cargo test --locked --offline native_windows_work_cards -- --ignored --nocapture --test-threads=1
```

The Cargo command requires the prepared `JECODE_WORK_INPUT`; it never reads
personal provider settings or executes the captured project commands.

Linux and macOS run the same conversations, from `tui::terminal::fixtures`, through
one filter: permissions, direct terminal input, startup with and without a provider,
the startup screen, light inks chosen through OSC 11, and a terminal that
only declares the 256-colour palette while speaking the keyboard protocol:

```text
cargo test --locked --offline tui::terminal::unix::native_tests::scenarios::native_unix -- --ignored --nocapture --test-threads=1
```

The tool card, authentication, MCP and LSP panels have no Unix fixture of their own.
Their Windows fixtures read cells back from the console to check ConPTY's translation,
which Unix terminals do not have; the shared rendering tests cover their content.

The active-history fixture resumes synthetic history, executes a local read and
holds a loopback model stream open. It exercises typing, resizing and Esc through
ConPTY, then verifies that the draft survives and the terminal is restored. It
uses isolated configuration and no provider account or external model request.

The reference-sheets fixture types `$` and `@` into a draft with an attachment,
filters, opens a folder and inserts both references, then cancels an empty result.
It also moves across and deletes references, checks attachments beside incomplete
quoted paths and sends a mixed request to a loopback endpoint. Unicode spaces stay
inside sent cards. One renderer paints at 44, 80 and 100 columns in both palettes.
The fixture reads console cells and cursor at card boundaries and after edits;
surfaces and other movement frames are checked in a VT model fed the same output.
It uses an isolated skill library, workspace and configuration.

The MCP fixture uses the real Windows renderer at 44 and 100 columns, covering
the list, add, form and Advanced panels (including unchecked and signed-out
states), successful calls and uncertain remote outcomes:

```text
cargo test --locked --offline tui::terminal::windows::native_tests::native_mcp::native_windows_mcp_panels -- --exact --ignored --nocapture --test-threads=1
```

An explicit live MCP OAuth check opens the selected provider in the browser,
registers or identifies Jecode, and waits for the user's approval. It discovers
tools, then refreshes and discovers again when the server issues a refresh token.
Credentials use an isolated fixture store removed when the test finishes. It
does not read personal Jecode configuration or execute service mutations.

```powershell
$env:JECODE_MCP_LIVE_PROVIDER = 'vercel'
cargo test --locked --offline mcp::auth::live::provider_oauth_roundtrip -- --exact --ignored --nocapture --test-threads=1
```

Choose `github`, `supabase`, `cloudflare` or `vercel`. GitHub also checks that
the Actions toolset is visible. The latest recorded live results are in
[MCP OAuth checks, 2026-11-03](../reports/MCP_OAUTH_2026-11-03.md).

On Unix, `cc` builds the interactive `exec` helper during the Cargo build, and the
test suite uses it again for strict-warning and PTY contract checks. Under test the
helper installs to `.tmp/native-tests`. Job-control cleanup uses `/proc` on Linux and
`/bin/ps` on macOS. Unix interrupt probes also use the system `stty` and `od`, and
owner-loss tests use `ps`.

## Opt-in language-server interoperability

Ordinary LSP tests compile an original Rust fixture server and require no
installed language server. The ignored interoperability tests use executables
explicitly selected by the developer, never download them and never read the
user's LSP configuration. They create isolated projects and configuration.

For example, in PowerShell after the normal toolchain setup:

```powershell
$env:JECODE_LSP_RUST = 'C:\Tools\rust-analyzer.exe'
$env:JECODE_LSP_CLANGD = 'C:\Tools\clangd.exe'
cargo test --locked --offline tools::lsp::live_tests -- --ignored --nocapture --test-threads=1
```

On Unix set the same two environment variables to the selected executables.
Use rust-analyzer compatible with the pinned Rust 1.100.1 toolchain. An official
toolchain component may need its compiler library directory on the server's
PATH; `JECODE_LSP_RUST_PATH` overrides PATH for that test server only.
`JECODE_LSP_RUST_TOOLCHAIN` selects the test server's Cargo toolchain, default
`1.100.1`. These variables do not configure Jecode's application defaults.

The Rust fixture disables sysroot source loading, build scripts and proc macros
and uses offline Cargo checks; it does not install rust-src. Cargo diagnostics
and analyzer diagnostics may arrive through different push/pull channels.
The C++ fixture supplies explicit compile commands and disables background
indexing. Both tests cover navigation, references, an introduced and updated
error, a warning, clearing diagnostics, external edits and unopened dependencies,
spaces, non-BMP text,
CRLF and instance reuse. Their timings describe these small fixtures only.
Record actual server versions and executed platforms when reporting results.

## Command confinement

The normal suite launches an original Rust probe inside the Workspace
confinement and checks permitted and denied file operations, inherited
confinement in descendants, and rejection of interactive terminals. On Linux and
macOS, `sandbox::unix_tests` also runs the system shell, `cc`, Git and any of
`cargo`, `node`, `npm` and `python3` the host has. On a kernel without Landlock they
skip with a printed reason, which the test harness hides when a test passes. CI sets
`JECODE_REQUIRE_CONFINEMENT` so that a job on such a kernel fails instead of staying
green with nothing checked. `sandbox::unix_escape_tests` covers routes around the
policy: loader variables and, on macOS, hard links, clones, other processes'
environments and signals. `native_unix_confined_commands_have_no_terminal` needs a
real controlling terminal, so it runs with the native conversations.

On Windows it also checks drive-root listing only for an installed Node.js
runtime. PowerShell and .NET
compatibility checks are opt-in because Windows cannot start some programs
inside the confinement from a service session (see
[Permissions](../usage/PERMISSIONS.md#platform-limits)). Run them from an
interactive user session:

```text
cargo test --locked --offline agent::execution::sandbox_tests::workspace_powershell_uses_installed_rust_tools_and_git_status -- --exact --ignored --test-threads=1
cargo test --locked --offline process::windows::sandbox_tests::workspace_native_powershell_runs_without_user_profile -- --exact --ignored --test-threads=1
cargo test --locked --offline process::windows::sandbox_tests::workspace_native_child_and_grandchild_enforce_file_policy -- --exact --ignored --test-threads=1
cargo test --locked --offline process::windows::sandbox_tests::workspace_native_loopback_client_and_server -- --exact --ignored --test-threads=1
cargo test --locked --offline tools::interactive::tests::windows::workspace_sandbox_runs_native_exec_and_rejects_interactive_terminal -- --exact --ignored --test-threads=1
```

## Installed-browser checks

These use an installed Chrome or Edge with isolated profiles under `target` or
`.tmp/` and a loopback site; no model request is made. Run them one at a time
after browser changes. The last one briefly opens a visible window.

```text
cargo test --locked --offline agent::browser_tests::native_browser_tool_delivers_images_and_preserves_only_named_profile_state -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline browser::tests::live_chromium_localhost_interaction_and_profile_persistence -- --exact --ignored --test-threads=1
cargo test --locked --offline browser::keyboard_live_tests -- --ignored --nocapture --test-threads=1
cargo test --locked --offline browser::live_tests::live_chromium_viewport_dimensions_and_validation -- --exact --ignored --test-threads=1
cargo test --locked --offline browser::live_tests::live_chromium_snapshot_semantics_logs_and_wait_diagnostics -- --exact --ignored --test-threads=1
cargo test --locked --offline browser::snapshot::tests::live_chromium_snapshot_values_text_and_refs -- --exact --ignored --test-threads=1
cargo test --locked --offline browser::live_tests::live_chromium_visible_viewport -- --exact --ignored --test-threads=1
```

The keyboard fixtures exercise printable keys and Enter in a textarea and form,
select-all/delete/undo/redo, reverse Tab, Unicode contenteditable input, a
single `type` sequence that follows Enter/Tab focus changes between grid cells,
1,000 keys within the default timeout, widgets that manage their own focus,
keys on buttons, checkboxes, modal dialogs and selections, and a `confirm` opened
by a key and then answered or closed from another controller. A key-up dialog
also verifies that partial-input diagnostics describe the current key's effects.
They inspect trusted DOM events and the resulting values and focus. CI and
release preparation run these checks on all four targets using installed Chrome
or Edge. The shared `tools/ci-chrome.sh` wrapper uses the runner's outer sandbox
because nested Chrome sandbox namespaces are disabled there; ordinary browser
launches are unchanged.

`http::tests::trusted_https_uses_os_tls_policy` accepts `https://example.com/`
and rejects `https://self-signed.badssl.com/` without account credentials. macOS
CI and release preparation run it explicitly to verify the native TLS boundary.

## Live provider checks

These make real requests with a saved account and are never part of offline
verification. They print no tokens.

ChatGPT checks use the selected saved ChatGPT account and consume plan usage:

```text
cargo test --locked --offline backend::openai::live::inspect_live_model_and_stream -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline backend::openai::live::live_tool_roundtrip_uses_context_and_selected_effort -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline backend::openai::live::live_image_and_tool_roundtrip -- --exact --ignored --nocapture --test-threads=1
```

Claude checks require an explicit absolute `JECODE_HOME` containing a
signed-in test account. They verify that extra usage is disabled before any
inference, use synthetic messages, make one request (stream) or two (tool round
trip) and bypass automatic retries:

```text
cargo test --locked --offline backend::anthropic::live::minimal_subscription_stream -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline backend::anthropic::live::subscription_tool_roundtrip -- --exact --ignored --nocapture --test-threads=1
```

The cache-reuse checks also require an explicit absolute `JECODE_HOME`. This
filter runs both the Claude check (four requests) and the ChatGPT check (three
requests) and prints token and cache counters:

```text
cargo test --locked --offline efficiency_live::durable_prefix_cache_survives_runtime_state_changes -- --ignored --nocapture --test-threads=1
```

`agent::compaction::live_tests::live_summary_and_resumed_readback_preserve_critical_work`
makes two Claude requests to check that a compaction summary keeps critical
task facts across a resume.

## Manual checks

Windows has interactive smoke fixtures that wait for keyboard input. Run one at
a time in a real console and follow the printed prompts:

```text
cargo test --locked --offline tui::manual_tests::composer_windows_smoke -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::manual_tests::resize_windows_smoke -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::persistence_smoke::sessions_windows_smoke -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::long_work_smoke::long_work_windows_smoke -- --exact --ignored --nocapture --test-threads=1
```

The `tui::specimen::` tests paint real cards and panels with synthetic events,
for example `tui::specimen::chapter_live::chapter_live` or
`tui::specimen::discovery::discovery_cards`. Run them with
`-- --exact --ignored --nocapture` to inspect the output.

`tui::specimen::catalog_sheets::catalog_sheets` emits routing, skills,
temporary-file, copy and Resume sheets at 44, 80 and 120 columns in both
palettes. The maintainer's local `.design/CHECK_CATALOG_SHEETS.cjs` compares
their text rows with the catalog; pass `--source PATH` for a separate source
checkout. This comparison does not check per-cell colours or host key delivery.
The WORK specimen requires `JECODE_WORK_INPUT`; run it through
`.design/CHECK_WORK.cjs`, which prepares the synthetic input.

### Check a terminal host

Synthetic fixtures cannot establish physical input, key interception, font and
emoji rendering or clipboard delivery. After the automated checks, use a
disposable conversation (for example with `JECODE_HOME` set to an absolute
scratch directory) in the terminal you want to support, and record the OS
version, architecture and terminal with the result.

| Check | Expected result |
| --- | --- |
| Compare `/help` and a diff with the 24-bit colours | Text is readable on every surface and added and removed rows look different. Without declared 24-bit colour, the palette's greener and redder diff rows are expected. |
| Paste multiline Unicode text, then press Ctrl+J | The text stays in the composer until you send it. Shift+Enter and Alt+Enter work only if the terminal reports them. |
| Scroll up during a response, then resize wide and narrow | The reading position stays anchored; Alt+End returns to following new output. |
| Open `/help`, `/settings` and `/routing` with a draft | Each panel keeps the draft and caret; Esc returns to the previous state. |
| Queue a message, interrupt, quit and resume | Drafts and pending messages are restored without an interrupted command running again. |
| Delete a disposable conversation from `/resume` | Ctrl+D marks it, Enter confirms, the list stays open and the content stays gone after a resize. |
| Quit with Ctrl+Q | The previous shell screen and terminal modes are restored. |
| `/copy` an answer with Unicode, trailing spaces, a code block and a quote | Each pasted selection matches the source exactly. |
| Drop a file whose path contains spaces, and paste an image with Alt+V or, on Linux and macOS, Ctrl+V | Both attach; after resume and `/export`, the export references the attachment without copying it. |
| On a Mac, type `@`, `[` and `{` with Option on your keyboard layout | The characters appear in the draft; none triggers a shortcut. |

## Development binary and installers

```text
cargo run --locked --offline -- --help
cargo run --locked --offline
```

The first command checks CLI startup without configuration; the second opens
Jecode with your normal user configuration in the repository directory. To work
in another project, run the built executable from that project by its absolute
path, or set `JECODE_HOME` to an absolute scratch directory to keep your real
configuration untouched.

The installers only copy a prebuilt executable; they never build. To check the
Windows installer without changing `PATH`, prepare a package and install it into
a disposable root:

```powershell
.\PACKAGE.ps1
$package = Get-ChildItem target\package -Directory | Select-Object -First 1
& "$($package.FullName)\INSTALL.ps1" -InstallRoot "$PWD\.tmp\install-check" -NoPath
& "$PWD\.tmp\install-check\bin\jecode.exe" --version
```

On Linux or macOS, run `sh PACKAGE.sh`, then
`sh target/package/jecode-<platform>-<arch>/INSTALL.sh /absolute/test/root`.
Packaging stops when its output directory exists; remove
`target/package/jecode-<platform>-<arch>` before a second run.

Both standalone package scripts use `tools/package-docs.txt`. Add a public
guide and any linked files under `docs/` to this list when they should ship in
the standalone package. Entries are paths relative to `docs/`, one per line.

Run `node --test tools/package.test.mjs` to check packaging with stub build
commands. The fixture checks the documentation inventory, links between the
included guides and refusal of an existing output directory.

## npm distribution checks

Node.js 22 or later and npm are needed for these distribution checks, not for
the standalone Rust executable. From the repository root, test the launcher:

```text
node --test npm/launcher.test.cjs
node --test tools/npm/release.test.mjs
```

Run the release tests after changing Windows adapters too: they compare every
runtime P/Invoke with `tools/npm/windows-abi.mjs`. Review each new API's documented
minimum Windows version before updating that inventory.

The [release runbook](../maintainers/RELEASING.md) describes staging and packing the platform
binaries. After preparing a tarball, replace the path below with the actual
tarball path and `<version>` with the package version from `Cargo.toml`. Run the
lifecycle fixture on each supported platform:

```text
node tools/npm/lifecycle.mjs path/to/giovannijecha-jecode-<version>.tgz
```

The fixture uses an isolated npm installation, local registry, and user home
to exercise real installation, update, removal, and native `--version`
execution without touching your normal installation or `~/.jecode` data.
These checks do not publish a package.

The npm terminal fixtures are opt-in. After packing locally, set
`JECODE_NPM_LAUNCHER` to the absolute path of
`target/npm-local/package/bin/jecode.cjs` and `JECODE_NPM_NODE` to Node's
absolute `process.execPath`. Run the fixture for the current platform:

```text
cargo test --locked --offline tui::terminal::windows::native_tests::native_npm::npm_launcher_native_tui -- --exact --ignored --nocapture --test-threads=1
cargo test --locked --offline tui::terminal::unix::native_tests::npm_tests::npm_launcher_native_tui -- --exact --ignored --nocapture --test-threads=1
```

The second command applies to Linux and macOS. CI supplies both paths and runs
the matching fixture through the packaged launcher and real terminal bridge.

## OS floors

[Platform support](../usage/PLATFORMS.md#supported-versions) lists the floors. To reproduce
a Linux release that meets its floor, link against the Debian 10 sysroot. This
needs `curl`, `sha256sum`, `dpkg-deb` and `cc`, and keeps its own target directory
because Cargo does not track the compiler wrapper's contents:

```sh
eval "$(sh tools/linux-sysroot.sh target/sysroot | sed 's/^/export /')"
CARGO_TARGET_DIR=target/floor cargo build --release --locked --offline \
  --message-format=json-render-diagnostics > target/cargo-release.jsonl
node tools/npm/release.mjs stage target/floor/release/jecode target/npm-stage/linux-x64 \
  target/cargo-release.jsonl
```

Pass the JSON lines from that single build to `stage`. It matches the executable
in Cargo's `compiler-artifact` message to the same package's `build-script-executed`
message. The ABI audit checks the main executable and the helpers whose bytes it
embeds from the reported `out_dir`; it does not search the build cache.

Run the test suite with the same compiler wrapper and target directory.
This exercises process cancellation with the release build's headers on
the host kernel:

```sh
CARGO_TARGET_DIR=target/floor cargo test --locked --offline -- --test-threads=4
```

To check the cancellation fallback, run the focused fixture on a Linux kernel
without `pidfd_send_signal`, such as Debian 10's 4.19 kernel. The fixture
cancels a command and checks that a descendant in another process group stops
holding its output pipe. It uses the running kernel even when the build uses
Debian 10 headers.

```sh
CARGO_TARGET_DIR=target/floor cargo test --locked --offline \
  process::unix::tests::cancellation_stops_a_descendant_in_another_process_group \
  -- --exact --test-threads=1
```

To run a build on an older distribution, unpack that distribution's root
filesystem, install its OpenSSL, and start the binary with
`unshare --user --map-root-user --mount --pid --fork` and `chroot`. No
administrator access is needed where unprivileged user namespaces are allowed.
The local Linux CI runner disables nested namespaces, so CI runs the executable
directly under the sysroot's `ld.so` instead.

From a Linux host, `sh tools/check-macos-rust.sh` lints the macOS Rust for both
architectures after `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.
It needs no Apple SDK, and it does not compile the C or Objective-C adapters or
run anything: only macOS CI establishes those.

## CI

[`CI.yml`](https://github.com/giovannijecha/jecode/blob/main/.github/workflows/CI.yml)
runs formatting, the offline build, all-target Clippy and the test suite, then
the platform's native checks: fullscreen, active-history Esc, direct-input, process and LSP
panel fixtures on Windows, the PTY fixture and native conversations on Linux and macOS, and the
native TLS check on macOS. It also builds a release executable, tests npm packaging and the
install/update/uninstall lifecycle, and runs the opt-in native terminal fixture
through the npm launcher. The required checks are
`Rust (Windows)`, `Rust (Linux)`, `Rust (macOS)` and `Rust (macOS Intel)`.

Windows and Linux jobs run on maintainer-hosted runners with fresh checkouts and
one-job credentials; the host rejects fork code before workflow steps run.
These jobs queue while the maintainer's machine is offline, and a queued or
skipped job is not a successful verification. The Linux job links against the
glibc floor. macOS runs on GitHub's hosted `macos-26` ARM64 and `macos-26-intel`
runners, for native terminal checks and the `darwin-arm64` and `darwin-x64` npm
artifacts, with `MACOSX_DEPLOYMENT_TARGET=11.0`.
