# Saved conversations

Jecode saves every conversation automatically under `~/.jecode/sessions/`. Each
conversation belongs to the directory where it started: you can resume it only
from that directory, and moving the project to another path does not move its
conversations. Starting `jecode` always opens a new conversation.

Each conversation owns one folder, `sessions/<project>/<session>/`, holding its
history, complete command output, [temporary files](TEMPORARY.md) and
[collaborator](COLLABORATION.md) data; the project's
[attachments](ATTACHMENTS.md) are shared in `sessions/<project>/attachments/`.
See [Files Jecode keeps](../reference/FILES.md). The folder is
created when the conversation first saves or uses one of those areas; only a
folder with a saved history is a conversation you can resume.

## Resume a conversation

```text
jecode resume
jecode resume SESSION_ID
jecode resume --last
jecode resume --last "Continue with the tests"
```

`jecode resume` opens a picker of this directory's conversations, and
`jecode resume --last` opens the most recent one. With a prompt or piped stdin,
the message is sent and Jecode exits; see
[Command line](CLI.md#continue-a-conversation). `jecode sessions list` shows
codes and full IDs without opening a conversation. Use `jecode sessions show CODE`
for the messages and details. In the TUI, `/resume` opens the same picker.
The newest conversations come first. Each row shows the code, a preview and
how long ago the conversation was active, or `current` for the open one. The
preview uses the first request, then the saved draft, then `New conversation`.
Filter by code, preview, previously saved title, provider, model or ID. Press
Enter to resume. After a successful save, quitting the TUI
prints only the resume command for a conversation with messages:

```text
jecode resume GJG3XS
```

After a successful single prompt, Jecode prints the same command to stderr only
if stdin, stdout and stderr are all terminals and `--json` is off. Pipes and
redirection suppress the command. Run it in the same folder to switch from a
single prompt to the TUI. To go the other way, quit the TUI and add a prompt
to the command, for example `jecode resume GJG3XS "Continue with the tests"`.

Resume restores the history, tool results, provider, model, effort,
[mode](MODES.md) and any unsent input. A conversation without
a saved mode resumes in Inspect, even if your default is Full, unless you
explicitly override it. Historical notes do not grant access. Resume uses the
current credentials for that provider. Interrupted requests and tool calls are
not replayed. Resume does not restart or reattach commands. Saved output and
recorded outcomes (`history:processes`) remain readable. For applications left
running by older versions, see [Legacy launches](INTERFACE.md#legacy-launches).
A conversation open in another Jecode process cannot be resumed or deleted
until that process exits.

Explicit CLI options replace the corresponding saved choices. If the old
provider is no longer configured, an explicit `--provider` and a usable model
can restore the portable history through the selected provider; defaults are
unchanged and provider-specific history retains its compatibility boundary.

`/new` starts a separate conversation with your saved defaults and keeps any
unsent text in the composer. `/model` switches the model inside the same
conversation instead.

## Session codes

A code such as `#GJG3XS` comes from the full session ID, not the prompt, list
position or model. Jecode makes no extra model request to name a conversation.
The code is local to the working folder. Reopening a conversation or changing
models does not assign a new ID. Existing titles stay in saved history.

Use `/resume GJG3XS` in chat or `jecode resume GJG3XS` in your shell. Codes
are case-insensitive. Omit the display prefix `#` in shell commands, where it
can start a comment. A code normally has six characters. If two IDs share one,
the list shows longer codes and Jecode refuses the ambiguous abbreviation.
Use the full ID for a permanent reference or if a code cannot be distinguished.

`jecode sessions list --json` includes the full `id`, the bare `code`,
`created_at_unix_ms`, `updated_at_unix_ms`, `prompts` and `preview`. The
`title` field contains an existing saved title or the displayed code.
The preview normalizes whitespace and shows up to 100 characters of the first
request, falling back to the draft if there is no request. Treat it as
conversation content when sharing output. `sessions show` and `sessions export`
also accept codes. Use the full ID for `sessions delete`.

## When a conversation is saved

A conversation is saved when you send its first request, before any provider
work starts, or when you add an attachment to the composer. Opening Jecode,
typing a draft or running local commands alone saves nothing, so a draft typed
before the first request is lost when you quit.

From then on, Jecode saves around every model request and tool call, and keeps
your unsent draft and the pending message. On resume, a
queued message becomes a paused draft: press Up in an empty composer to take it
back, then Enter to send it. Nothing pending is sent automatically.

If you send a task before any provider is configured, it returns to the
composer. A draft with attachments can still be saved; it uses whichever model
is configured when resumed.

## After an interruption

If Jecode stops unexpectedly, resuming shows exactly what is known:

- Tool calls whose results were saved keep them, with their file diffs.
- A call that had started but whose result was not saved is marked **unknown**.
  Check the project files and anything else it could have affected before
  retrying.
- Calls that had not started are marked **not executed**.
- Partially streamed text is kept as incomplete.

A saved `process_id` alone does not establish success. Check saved output and
the effects of the command before running it again. A forced exit can lose the
latest unsaved draft edit or streamed text.

If the initial save fails, Jecode does not contact the provider or run tools.
Fix the storage problem and send the work again. A damaged final save is
recovered from the previous complete one, with the incomplete bytes kept
separately. Damaged earlier records, unsupported formats and conversations from
another directory are reported and left unchanged. The current journal format
is version 4, with version 2 session state. Experimental versions do not migrate
older saved formats; those conversations cannot be resumed by this build.

Earlier versions kept each conversation's files side by side in
`sessions/<project>/` (`SESSION_ID.jsonl` and its sidecars, with `outputs/`,
`collaboration/` and a separate `~/.jecode/tmp/` tree). This build reports those
conversations in `/resume` and at startup as using an earlier storage layout,
and refuses to resume or delete them. It does not move, convert or remove any of
their files; their attachments stay in the shared pool while those histories
refer to them.

## Delete a conversation

In the TUI's `/resume` picker, select a conversation and press Ctrl+D to mark it,
then Enter to confirm; Esc or Ctrl+C cancels. The picker stays open.
From a terminal, `jecode sessions delete SESSION_ID` asks for confirmation;
add `--yes` when there is no terminal.

Save your work in any applications the conversation started before confirming.
Deletion stops the conversation's processes and their supervised descendants.
It also stops [legacy launches](INTERFACE.md#legacy-launches) from that session,
even after restarting Jecode. Jecode checks the records, asks the active
guardians to stop their groups and waits for them to release their locks before
rechecking the files for removal. It never signals a program by a saved PID.

Deleting removes the conversation's saved history, recovery copies, complete
command output and [temporary files](TEMPORARY.md). Attachments are removed when
no other saved conversation uses them. Project files and
[exports](COPY_AND_EXPORT.md#export) stay. If the conversation had
[collaborators](COLLABORATION.md#stop-close-and-recover), Jecode keeps their
histories, files and records in the conversation's `collaboration/` folder and
reports the location. It does not manage or remove private project copies left
by older versions. The deleted conversation no longer appears in `/resume`.

The files Jecode removes are checked before deletion, and the history goes
last. Inside the temporary area, Jecode removes symbolic links and Windows
junctions without following them. A link in the area's root, its ownership
record, an ancestor or saved outputs still blocks deletion. Check the named
entry and restore the original directory or record, including the exact spelling
and capitalization of the record's filename, before retrying. Entries of
the conversation's folder that Jecode does not recognize are left in place and
named in the result. The empty `session.lock` and its folder stay, because
another Jecode process may hold or wait on that lock; they are not a
conversation.

Deleting the current conversation opens a new one with your defaults and keeps
your unsent input. If deletion stops partway, the history stays in `/resume`,
but some files may already be gone. Press Tab in the picker to read the full
error for the last attempt. Scroll with the arrow keys and press Esc to return.

On Windows, a file open in another application can block deletion (`os error 32`).
Close the file named in the error, then press Ctrl+D and Enter again. Paths such as
`tmp/logs/check.txt` are relative to the conversation's folder. If a temporary
file blocks deletion, Jecode keeps the saved command output for that conversation.

Conversations have no automatic expiry.

Jecode cannot delete unsupported saved formats or the earlier storage layout
through the picker: deletion needs a valid document to check ownership of
associated files. Remove those files manually when you no longer need them;
Jecode leaves them unchanged.
