# Project instructions

Put project rules in an `AGENTS.md` file: coding conventions, required checks,
files to leave alone. Jecode reads these files before every new turn, in the
TUI, plain chat, single prompts and pipes. Other coding agents use the same
format, so one file can serve all of them.

```markdown
# Project rules

- Keep changes focused on the requested behavior.
- Preserve public interfaces unless the task changes them.
- Run `cargo test` before reporting a change as complete.
- Write code, comments and documentation in English.
```

## Create one with /init

In the TUI or `--plain`, run `/init`; from a terminal, run `jecode init`. The
current model inspects the project and
creates or updates the `AGENTS.md` in the launch directory, keeping useful
existing content and adding only conventions and commands it can verify. It is a
normal agent turn, so it uses your model and permission level as usual. If a
turn is running, `/init` waits until it ends. The new instructions apply from
the next turn. `jecode init` runs the same task once and exits; like any single
run, it refuses permission requests because nobody is there to answer them.

## Which files apply

Jecode reads files named exactly `AGENTS.md`. Each file applies to its own
directory and everything below it. Started in `project/web/`, inside a
`workspace/` folder:

| File | When it applies |
| --- | --- |
| `workspace/AGENTS.md` | Always: it encloses the directory you started in. |
| `workspace/project/AGENTS.md` | Always, for the same reason. |
| `workspace/project/web/AGENTS.md` | Always: it is the directory you started in. |
| `workspace/project/web/src/AGENTS.md` | Once the conversation names a path in `src/`. |
| `workspace/project/api/AGENTS.md` | Never: `api/` is not part of this work. |

Files are listed from the outermost directory inward. Where two conflict for a
path, the file nearer to that path takes precedence, and compatible rules from
enclosing files still apply. Your explicit requests take precedence over project
instructions, and Jecode's tool rules always apply.

- Only the filesystem decides. Git, worktrees and submodules play no part, so a
  folder behaves the same whether or not it is a repository.
- Enclosing directories are read up to your home directory when you start inside
  it, otherwise up to the root of the drive. A command changing directory does
  not move this boundary.
- A directory below the starting one is named by an `@path` reference in your
  message or by a file tool call: reading, listing, searching or editing a path
  there, or running a command with that working directory. Search results and
  command text name nothing. The name stays in scope after compaction and
  `/resume`, so a temporarily missing folder's rules apply again once it
  returns.
- `.git`, `.tmp`, `node_modules`, `.venv` and `vendor` hold other material, such
  as packages or temporary checkouts, and are never crossed: files inside them
  do not join, and when you start inside one, nothing beyond it is inherited.
  Its own `AGENTS.md` is still read. Directory links and junctions below the
  starting directory are not followed.
- Other names, such as `JECODE.md`, are not read, and `@file` references inside
  instructions are not expanded. If you used `JECODE.md` before, move its content
  into `AGENTS.md`.

## When changes take effect

Each new turn reads the applicable instruction files once, and what it read
stays fixed for the rest of the turn, including after compaction. Edits,
additions and deletions, even ones made by the agent during a turn, apply from
the next turn. A file whose folder the turn names for the first time is read
then and joins the next request. A queued `@path` reference brings its rules
with the request that first carries that message. After `/resume`, the next
turn reads the current files.

Instructions enter the model's context without changing the saved conversation.
They travel in an instruction snapshot, together with the skill list, at the
end of the first request that needs them. Each snapshot contains the current
instructions in full. A later snapshot replaces it, and one that lists no
instructions withdraws the earlier rules. An unchanged snapshot is not sent
again, so a change adds one snapshot instead of altering
the start of every later request, and the earlier conversation stays reusable
from the provider's prompt cache. After compaction or `/resume`, the current
snapshot is sent again when needed, so a summary cannot carry removed rules
forward.

An isolated collaborator reads its own project files in the copy and refreshes
the enclosing files of the original project at the start of each turn.

## Requirements and errors

`AGENTS.md` is optional; a missing or empty file adds nothing. Files must be
regular UTF-8 text (a byte-order mark is accepted). A linked `AGENTS.md` must
point inside the starting directory or, for an enclosing file, inside its own
directory. Applicable instructions are read in full and count toward the
selected model's context window.

For the starting directory and the directories enclosing it, an unreadable
file, invalid UTF-8, an instruction path that is not a file, a link pointing
outside its directory stops the request before anything is sent. Fix or remove
the cause, or start Jecode in another folder,
and send the request again. A file below the starting directory that cannot be
used is not loaded; the snapshot names it with the reason instead, so the model
knows the rules exist and can read the file itself. Directories that are never
named are never read, so a folder Jecode may not access elsewhere in the tree
blocks nothing. Known credentials are masked before instructions reach the model.
