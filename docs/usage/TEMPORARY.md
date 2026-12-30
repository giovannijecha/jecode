# Temporary files

Each conversation gives the model a working area for one-off scripts, probes,
logs, reports, screenshots and browser data outside the project tree.

```text
~/.jecode/sessions/<session>/tmp/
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
  creates missing parent directories inside the area. The colon matters:
  `tmp:probes/check.sh` is in the session's working area, while
  `tmp/probes/check.sh` is relative to the project directory.
- Commands start in the project directory with `JECODE_TMP` and `TMPDIR`
  pointing to the area. In `execute`, pass standalone `tmp:probes/check.sh`
  words in `executable`, `args` or `cwd` (they resolve directly to the session
  area), or read `JECODE_TMP` from the environment inside the child program.
  `TEMP` and `TMP` point there too, except on Windows when the area's path is
  260 characters or longer, as can happen for a collaborator's area under a long
  home path; then they keep their inherited values. On Linux, a long session
  path can give `TMPDIR`, `TMP` and `TEMP` a short private link under `/tmp` so
  programs have room for Unix socket names. The files are in the same session
  area; `JECODE_TMP` is unchanged. Use `tmp:` or `JECODE_TMP` for references
  that must work after resume. If the short link cannot be created, the
  variables keep the session path. Programs that ignore them still need
  explicit output paths.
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
compaction and resume. File tools reject links and junctions inside the area
and paths that escape it. Images and PDFs read from the area are copied into
[attachment storage](ATTACHMENTS.md) so the model can read the stored copy
even if the original changes or disappears.

## Lifetime

Working files survive interruptions and quitting. Resuming the conversation
reconnects the model to the same area without rerunning tools. Starting a new
conversation leaves the previous area intact. An area alone does not make a
conversation resumable.

[Deleting a conversation](SESSIONS.md) removes its own working area.
