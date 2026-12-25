# Project instructions

Use `AGENTS.md` for decisions that should be the same on the next task: which
module owns a change, how to verify it and what to leave alone. Put the file
in the narrowest directory that covers the work. No setup command is needed.
Jecode reads applicable rules in fullscreen chat, plain chat, single prompts
and pipes.

For example, a Rust project might have this file at its root:

```markdown
# Project rules

- Keep argument parsing in the CLI module. The renderer consumes parsed values.
- When changing a flag, test a valid invocation and an invalid value with
  `cargo test --locked --offline` before updating the command reference.
- Use synthetic account data. Never load a personal profile in a test.
```

Keep the current task in your message, reusable procedures in
[personal skills](SKILLS.md) and instructions for human readers in the project
manual. Do not put credentials in any of these files. If the rules are local
only, keep them out of source control. In a linked Git worktree, an ignored file
in a different checkout is not an enclosing instruction file.

To check scope, start a new turn and ask *Which project rules apply to
`@src/main.rs`?* Substitute a file in your project. Rules for `src/` do not
apply to sibling folders or grant tools that [the current mode](MODES.md)
withholds.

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
| `workspace/project/api/AGENTS.md` | Never: `api/` is outside the starting directory and does not enclose it. |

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
  as packages or temporary checkouts. Jecode does not descend into them for
  rules. If you start inside one, the climb stops before that folder. The
  starting directory's own `AGENTS.md` is always checked. Directory links and
  junctions below the starting directory are not followed.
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

Jecode adds the complete applicable instructions to the first model request
that needs them. When a file changes or another directory comes into scope,
a new project snapshot replaces the earlier rules. If no rules remain, Jecode
explicitly withdraws them. The [skill catalog](SKILLS.md#how-the-model-uses-skills)
updates independently: editing `AGENTS.md` does not repeat the list of skills.

Updates stay where they were first sent, keeping earlier requests reusable
as a prompt cache prefix. After compaction or `/resume`, Jecode restates the
current rules when needed so a summary cannot carry removed rules forward.

Collaborators start in the same project as the main agent. Each loads more
specific instructions as its own conversation names paths in the project.

## Requirements and errors

`AGENTS.md` is optional; a missing or empty file adds nothing. Files must be
regular UTF-8 text (a byte-order mark is accepted). A linked `AGENTS.md` must
point inside the starting directory or, for an enclosing file, inside its own
directory. Applicable instructions are read in full and count toward the
selected model's context window.

For the starting directory and the directories enclosing it, an unreadable
file, invalid UTF-8, an instruction path that is not a file, or a link pointing
outside its directory stops the request before anything is sent. Fix or remove
the cause, or start Jecode in another folder,
and send the request again. A file below the starting directory that cannot be
used is not loaded; the snapshot names it with the reason instead, so the model
knows the rules exist and can read the file itself. Directories that are never
named are never read, so a folder Jecode may not access elsewhere in the tree
blocks nothing. Known credentials are masked before instructions reach the model.
