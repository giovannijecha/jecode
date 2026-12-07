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
- `search` searches one named text file, not a temporary directory. Pass its
  match `path` and `byte_offset` to `read` to open the match.
- The `web` and `browser` tools save responses, crawl data, snapshots,
  screenshots, logs and unnamed browser profiles here.

The model is told the area's location in every request, including after
compaction and resume. Links, junctions and paths that escape the area are
rejected. Images and PDFs read from the area are copied into
[attachment storage](ATTACHMENTS.md), so their `attachment:ID` survives cleanup.

## Inspect and clean up

| Command | Effect |
| --- | --- |
| `/tmp` | Show the area's path, file and directory counts and total size. |
| `/tmp clean` | Delete this conversation's temporary files. |

Temporary files are never deleted automatically: they survive finished turns,
interruptions and quitting, and resume reconnects the conversation to the same
area without running any tool again. `/new` starts a new conversation with a new
area and keeps the previous one. To clean an older conversation's area, resume
it and run `/tmp clean`. Deleting a conversation from `/resume` removes its area
entirely. An area alone does not make a conversation resumable.

`/tmp clean` first stops browsers the conversation is using. It never touches
project files, saved conversations, complete command output or named browser
profiles under `~/.jecode/browser/profiles/`. It runs only when the conversation
is idle; during a turn it waits as a pending message.

Cleanup rejects links and special files, and records its intent and result in
the conversation. If it fails or Jecode stops during it, some files may already
be gone: run `/tmp` and check before retrying or relying on old `tmp:` paths.
