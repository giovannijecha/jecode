# Performance measurement

Jecode includes opt-in probes for UI work, model-stream parsing, file edits,
session storage and process startup. This page explains how to run the probes
and interpret their scope. The latest recorded measurements are in
[Historical performance results](../reports/PERFORMANCE_RESULTS.md); each
section identifies its measured date and host.

For measurements of completed coding tasks, see the
[historical Jecode, Codex and Claude Code benchmark](../reports/AGENT_BENCHMARK_2026-11.md).
The probes below measure individual components. Task comparisons need a shared
workload and evaluator.

## Measurement rules

- Build before timing and use release builds (`--release`) unless a probe says
  otherwise.
- Run variants serially with no builds, CI jobs or other probes in progress.
- Compare versions in A/B/B/A order, with warmups before each block.
- Keep fixture setup, resets and output verification outside the timed interval.
- Keep captured output in the ignored `.tmp/` directory.
- Report what a probe measures. Local probes measure Jecode's own work; they do
  not establish keyboard-to-pixel latency, provider latency or whole-turn speed.

## Probes

Run each probe with
`cargo test --locked --offline --release <name> -- --exact --ignored --nocapture --test-threads=1`.

| Probe | Measures |
| --- | --- |
| `tui::measurement_tests::composer_stream_scroll_and_capture` | Typing in a large draft, appending formatted text, selecting and scrolling large histories, capturing input. Prints samples in microseconds. |
| `tui::transcript::rebuild_tests::long_answer_tool_toggle_measurement` | Ctrl+O layout work after a very long answer. |
| `tui::render::tests::active_tests::active_long_history_frames` | Frames of a 200- and 1000-turn history while it keeps streaming, finishing tool calls, scrolling and resizing: frame time percentiles, frames with layout still pending, and how many frames each new stream needs to become visible. |
| `backend::openrouter::stream::tests::tool_argument_stream_bench` | Parsing and assembling a large tool argument split into many stream fragments. |
| `tools::files::streaming::measurements::large_batch_edit_measurement` | A multi-edit batch on a 32 MiB file. |
| `sessions::measurement_tests::session_history_and_listing` | Journal append, load, resume, context projection and listing. Writes CSV files under `target/measurements/`. |
| `sessions::measurement_tests::windows_command_supervisor` | Supervised versus direct process launch on Windows. Writes `target/measurements/windows-process.csv`. |
| `tui::measurement_tests::mixed_history_scroll` | Wheel steps over a resumed history of settled turns with prose, code, tables, tool cards with large results and very long answers: the full application step, layout alone, input capture and loop polling. Prints microseconds and VT bytes. |
| `tui::measurement_tests::own_history_scroll` | The same steps over a copy of one saved conversation, in an isolated home. Prints only timings and byte counts. See [Measuring your own conversation](#measuring-your-own-conversation). |
| `tui::terminal::windows::native_tests::native_windows_input_to_vt_latency` | One key and a four-character batch through ConPTY to the TUI's VT output. Each sample follows the previous frame, so ConPTY frame pacing dominates single keys. |
| `tui::terminal::windows::native_tests::native_windows_scroll_latency` | Wheel notches and ten-notch flicks over a resumed mixed history through ConPTY at 80 x 24 and 160 x 50: when the reading counter changes, when output settles, and rows moved per notch. |

The live cache and compaction checks in
[Development and testing](TESTING.md#live-provider-checks) use real accounts and
are not reproducible probes.

## Measuring your own conversation

`own_history_scroll` scrolls a copy of one saved conversation, so a slow
history can be measured without sharing it. It copies the journal into a
temporary home and accepts only settled conversations with no active turn,
pending question or queued input. Collaborator auto-resume is disabled for
the measurement. It prints only timings and byte counts; it does not continue
agent work or call a provider. On PowerShell:

```powershell
$env:JECODE_MEASURE_JOURNAL = 'C:\path\to\session.jsonl'
$env:JECODE_MEASURE_DIRECTORY = 'C:\path\to\project'
cargo test --locked --offline --release tui::measurement_tests::own_history_scroll -- --exact --ignored --nocapture --test-threads=1
Remove-Item Env:JECODE_MEASURE_JOURNAL, Env:JECODE_MEASURE_DIRECTORY
```

Journals are at `sessions/<project>/<session>/session.jsonl` in the Jecode
home (see [Files Jecode keeps](../reference/FILES.md)); the session folder's
name identifies the conversation, and
`JECODE_MEASURE_DIRECTORY` is the folder where it was started.

## Real-task evidence

A saved task can explain one observed workflow. Capture its original delivery
before review changes it, and keep repair work as a separate phase. A selected
case alone does not establish a comparison with another harness or a measured
improvement.

### Freeze the inputs and delivery

1. Record the source baseline, task-owned paths, initial dirty state, exact user
   request, loaded instruction/skill revisions, model, effort, provider route
   and mode. Start in the intended worktree when that is the task's
   working folder. Record `git rev-parse HEAD` and `jecode --version` when the
   task starts; the latter identifies the command launched then. If the session
   was already running, keep its build as unknown rather than inferring it from
   today's installed executable.
2. After the task settles, copy its session-owned journal, summary, outputs and
   any temporary or collaborator files needed to interpret the work into an
   ignored `.tmp/studies/TASK/` directory. Record the UTC cutoff and hashes of
   the copied files. Exclude live lock files and leave the source unchanged.
   Copy only this session's evidence, keeping account stores, configuration
   credentials and unrelated sessions outside the capture.
3. Save the task's delivered tracked diff and its new files before repairs.
   With `TASK`, `BASE`, `PATH_1` and `PATH_2` replaced by the capture name,
   recorded baseline and explicit task-owned paths, Git can write the binary
   patch without shell text re-encoding:

   ```text
   git diff --binary --output=.tmp/studies/TASK/DELIVERED.patch BASE -- PATH_1 PATH_2
   git ls-files --others --exclude-standard -- PATH_1 PATH_2
   ```

   Create the capture directory first. Copy the listed new files under a
   separate delivered-files directory, preserving their relative paths and
   hashes: an ordinary diff does not include untracked files. Preserve the
   initial dirty-state record so pre-existing changes are not attributed to
   the task. Record the final verification receipts and answer at this cutoff.
4. Keep raw captures private and local. Published findings follow the
   [report rules](../reports/README.md) and omit credentials, personal
   instructions, source content and command output that are not meant to be
   shared.

### Reconcile before interpreting

Reconstruct the append journal in sequence, checking message and event offsets.
Separate ordinary completions, historical title requests, compaction and descendants, and
retain missing usage as missing. Keep cache reads, cache creation and uncached
input distinct; reasoning tokens, when reported, are part of output. Do not
sum repeated streaming usage snapshots as separate requests.

Use explicit grains for tool calls, archived `steps` executions and per-file
results. Inspect each file's error in a multi-file result. A nonzero command
exit needs its command's meaning and recovery before it can be classified;
compile/test feedback and no-match searches are not interchangeable with a
provider failure.

Distinguish response-level batching from concurrent execution. Union timing
intervals before calculating elapsed shares; request preparation, first update
and response intervals are not independent sums. A first update can be hidden
reasoning or working activity rather than visible text. A yielded command can
keep running after its tool invocation ends, so use its process outcome too.

Review the original delivery against the requested behavior, then record
repairs separately. Proposals from one trace remain hypotheses until a
comparable run supports them.

## Comparing coding agents

- Record each harness build, the primary model and effort, provider route,
  task revision, evaluator, resource limits and run order. Use the same task
  inputs and acceptance criteria for both harnesses in a pair.
- Count solves by the evaluator's full-success criterion and give the
  denominator. Retain failed attempts and report the reason for any exclusion
  or retry. Identify which tasks were already used for development. Use a
  fresh task sample to assess performance beyond those cases.
- For elapsed-time and usage comparisons at matched quality, use pairs where
  both harnesses solved the task. State the phases included in the timing.
  Report how many pairs have complete usage, and record the rates and date used
  for any API-equivalent estimate.
