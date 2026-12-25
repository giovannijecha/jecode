# Temporary files

Each conversation has its own working area for disposable files: one-off
scripts, probes, logs, reports, screenshots and browser data. Using it keeps
throwaway files out of your project.

```text
~/.jecode/sessions/<project>/<session>/tmp/
```

The area belongs to the conversation, not to the running Jecode process. It is
created on first use, inside the
[conversation's folder](../reference/FILES.md#stored-files), and moves with
[`JECODE_HOME`](../reference/FILES.md#jecode-home). Complete
command output is kept separately in the same folder's `outputs/`. A
collaborator's area is in its own session folder, inside the main
conversation's `collaboration/` folder.

## How the agent uses it

In [Inspect](MODES.md#inspect), the model can read, list and search temporary material.
Jecode still saves data here, such as web responses. Only Full lets the model
use `write`, `edit` or commands, even inside this area.

- File tools accept `tmp:relative/path`, for example
  `{"path": "tmp:probes/check.sh", "content": "printf 'ok\\n'\n"}`. `write`
  creates missing parent directories inside the area.
- Commands start in the project directory with `JECODE_TMP` and `TMPDIR`
  pointing to the area, so a command can write `"$JECODE_TMP/report.txt"`.
  `TEMP` and `TMP` point there too, except on Windows when the area's path is
  260 characters or longer, as can happen for a collaborator's area under a long
  home path; then they keep their inherited values. Programs that ignore those
  variables still need explicit output paths.
- `read` and `search` on a `tmp:path` missing from the agent's own area fall
  back to the areas of the agents above it or, for a main agent, its collaborators.
  `tmp:<agent>:path`, for example `tmp:a2:report.txt`, names one collaborator's
  file. Other agents' files are read-only; `write` and `edit` stay in the
  agent's own area.
- Use `list` or `search` on `tmp:` or a directory such as `tmp:reports/` in the
  agent's own area. For example, search a crawl's `pages_path` with
  `pattern: "*.txt"` to scan the extracted text instead of raw responses.
  Pass the block's `path` and the matching line's `byte_offset` to `read`.
  Directory walks do not extend to other agents' areas.
- The `web` and `browser` tools save responses, crawl data, snapshots,
  screenshots, logs and unnamed browser profiles here.

The model is told the area's location in every request, including after
compaction and resume. Links, junctions and paths that escape the area are
rejected. Images and PDFs read from the area are copied into
[attachment storage](ATTACHMENTS.md), so their `attachment:ID` survives cleanup.

## Inspect and clean up

Use these commands in [plain chat](CLI.md#plain-chat). For an inactive
conversation, use the [shell commands](#find-large-areas-without-resuming).

| Command | Effect |
| --- | --- |
| `/tmp` | Show the area's path, file and directory counts and total size. |
| `/tmp clean` | Delete this conversation's temporary files. |

Temporary files are never deleted automatically: they survive finished turns,
interruptions and quitting, and resume reconnects the conversation to the same
area without running any tool again. `/new` starts a new conversation with a new
area and keeps the previous one. Deleting a conversation from `/resume` removes its area
entirely. An area alone does not make a conversation resumable.

`/tmp clean` first stops browsers the conversation is using. It never touches
project files, saved conversations, complete command output or named browser
profiles under `~/.jecode/browser/profiles/`. Run it when the conversation is idle.

`/tmp clean` rejects links and special files, and records its intent and result in
the conversation. If it fails or Jecode stops during it, some files may already
be gone: run `/tmp` and check before retrying or relying on old `tmp:` paths.

## Find large areas without resuming

Run `jecode sessions tmp` in the project folder (or use `jecode -C DIR sessions tmp`).
It lists existing areas by logical size, largest first. Each collaborator has a
separate row, not included in its parent's size. The total excludes ownership
records, links and special files. It is not a prediction of free disk space.
An area without a saved session can be measured but cannot be cleared here.

Copy one target from the list: `SESSION_ID` for a main conversation or
`PARENT_ID/CHILD_ID` for one collaborator. Replace `TARGET` below with that value.

```text
jecode sessions tmp TARGET
jecode sessions tmp TARGET --json
jecode sessions clean-tmp TARGET
```

The first two commands only preview. Text shows the first ten affected `tmp:`
paths in name order; JSON lists all of them. These are paths in the selected
area, not a search of the transcript. References to the removed files,
including `tmp:AGENT:path` for a collaborator, can no longer retrieve them. A
different area may still supply a file with the same name.

`clean-tmp` checks the saved session and takes its writer lock (also the parent's
for a collaborator). Close the conversation first. It shows the impact on stderr;
type `clean` to confirm or press Enter to cancel. Without a terminal, explicit
`--yes` is required. An already empty area needs no confirmation and reports
`"cleaned": false` in JSON. Empty directories and zero-byte files still count
as entries to remove.
Links and special files block cleanup. Only the selected area's contents are
removed. Its ownership record, journal, saved `output:`, attachments, other
areas and persistent state stay unchanged. If interrupted, preview the
remaining files again before retrying.
