# Terminal interface

Running `jecode` in an interactive terminal opens the fullscreen interface
(TUI). It shows one conversation above a composer where you type, and keeps
working while you read, type or open menus. Every key is listed in
[Commands and keys](../reference/COMMANDS.md).

## The screen

From top to bottom:

- **The conversation.** Your sent messages are inset two cells with a `→`
  marker on the first line, in muted italics on a full-width background. A `●`
  marks the first line of each reply, with text inset two cells including on
  wrapped lines. Consecutive [tool calls](TOOL_ACTIVITY.md) collapse into a
  centered `─ tool use ─` (or `─ tool use · N ─`) rule.
- **The composer.** Your draft, inset two cells with `→ ` on the first line
  like sent messages, between two horizontal rules. Menus open here.
- **The footer.** The active [mode](MODES.md) and working directory on the
  left; the model, effort and context on the right.

### Startup screen

Before opening the TUI for the first time, run `jecode setup` in a terminal
(see [Providers](PROVIDERS.md#connect-from-the-command-line)). Once configured,
a new conversation opens directly on the empty composer. Type a task,
use `/` or Ctrl+G for commands, or choose `/resume` to open a
[saved conversation](SESSIONS.md).
Check for updates from the command line with `jecode update --check`.

## Send messages

Type and press Enter. Ctrl+J inserts a newline; Shift+Enter and Alt+Enter also
work when your terminal reports them separately. Pasted text keeps its line
breaks. The composer grows to show up to a third of the screen, five to ten
rows, and scrolls around the caret.

A text paste of at least eight lines or 1,000 characters normally folds into
one block labeled with its line count, such as `Paste · 8 lines`.
Backspace or Delete removes the whole block. Sending includes
the text, not the label. A draft restored from disk can show the full text.
Slash commands stay visible: if an edit puts a command before a folded block,
remove the block before running the command. For files and clipboard images,
see [Attachments](ATTACHMENTS.md).

Type `/` to open the command list; your draft filters it. Up/Down select, Tab
completes the name and Enter runs it. Press Ctrl+G instead to open the same
commands with a separate filter. Your draft and caret are preserved while
the list is open. Use `/` when the command takes arguments.
[Commands and keys](../reference/COMMANDS.md) has the full reference.

## Reference skills and files

Type `$name` to ask for a [personal skill](SKILLS.md#ask-for-a-skill) or `@path`
(or `@"path"` when a path contains spaces) to name a file in the working
directory. A reference is plain text and takes no snapshot: unlike an
[attachment](ATTACHMENTS.md), the model reads the skill or file as it is when
your request needs it, under your current [mode](MODES.md).

## While the agent works

Follow the current turn phase after the latest message (`Preparing request`,
`Waiting for model`, `Thinking`, `Working`, `Writing the response` or a retry
countdown). Elapsed time and the interrupt key appear on the right when space
permits. You can keep editing the draft.

- **Add a message.** Press Enter to queue it for the next turn. The upper
  composer rule shows `Queued`. Press **Ctrl+T** to steer the active turn
  instead: the rule switches to `Steering`, and the agent receives the message
  before its next model request. Only one message can wait at a time.
- **Take it back.** Press Up in an empty composer to edit the pending message
  (whether queued, steering or paused), unless the agent has already accepted it.
- **Stop.** Press Esc or Ctrl+C in the composer. If a menu is open, close it
  first. Stopping a turn keeps your draft; send a new message to continue.
- **Use menus.** `/model` and `/effort` open immediately; changes
  for this conversation apply from the next turn. `/copy` and `/mode` also run
  immediately. `/new`, `/resume`,
  `/export` and `/exit` wait until the turn completes and any open menu
  closes. Queued messages, returning collaborators and finished processes
  continue without waiting for an open panel to close (only `/resume` holds
  dispatch). If the turn stops or fails, a waiting command returns as a draft
  and does not run.
  With slash completion open, Enter accepts the selected full command before
  queueing it. Commands with arguments keep their typed text. Ctrl+G lists
  waiting commands too, in dim text marked `after this turn`; they
  cannot be selected there and are never queued.

When a turn finishes, its statistics appear directly below the reply.
For example, `2.0s · ↑ 18.4k · ↓ 842 · 94% cache` means two seconds,
about 18,400 input tokens, 842 output tokens and 94%
of input reused from cache. The totals cover the turn's requests, not just the
final answer. Missing counters or limited space can leave out a figure.
The footer's [context percentage](LONG_WORK.md#context-and-compaction)
measures how much of the input budget is in use. A failed turn leaves its
error in the conversation.

If a turn stops or fails before producing any answer or tool activity,
your message and any queued message that had joined the turn return to the
composer as one draft, with their attachments, and leave the conversation.
Once the turn has output, a message that joined it stays in the conversation. A
queued message that had not joined returns to the composer when the composer is
free; otherwise it waits on the upper rule as a `Paused` draft, which is never
sent automatically. Up in an empty composer takes it back.

See [Collaborating agents](COLLABORATION.md) for parallel work.

## Notices

Short notices appear on the composer rules or just above them, not in the
conversation. A queued draft takes priority on the upper rule and your reading
position on the lower one.

- **Results** such as a copy confirmation clear after five seconds or when
  you edit the draft.
- **Warnings** appear in amber and clear after ten seconds or when you edit
  the draft. Moving the cursor does not dismiss them.
- **Errors** appear in red and stay until the next submission. They can include
  a recovery hint, such as running `jecode providers` to replace a rejected API key.
- **Retries** show a countdown such as `Retrying in 4s`; see
  [Long-running work](LONG_WORK.md#connection-problems).

## The footer

The footer wraps on narrow screens. The context percentage turns amber
within three points of the **Auto-compact at** threshold. It shows the last
provider reading as a share of the usable input budget; a leading `~`, as in
`~52%`, marks an estimate of the next request when it differs from that reading
by at least one percentage point. `<1%` means a little context is used; `?` means there is no
reliable figure yet. See
[Long-running work](LONG_WORK.md#context-and-compaction).

## Menus and panels

Menus and panels open in place of the composer. Type to filter even short
lists. Use Up/Down to move and Enter to choose. The highlighted row shows
focus, not necessarily the value marked `current`. Esc or Ctrl+C goes back one
level, cancelling a pending confirmation first.

In `/model`, start with the current provider's models. Tab lets you choose
another configured provider. Press Enter on a model to choose its effort.
Saved defaults and provider credentials are managed from the command line
(`jecode setup`, `jecode providers`, `jecode settings`); see
[Configuration](../reference/CONFIGURATION.md).

From a sheet that Ctrl+G opened, a command that opens another sheet shows it
over your draft; Esc returns to the **Commands** sheet one level at a time, and
a choice returns you to the composer. `/new` and `/resume` carry your draft into
the conversation they open; a resumed conversation's own saved draft joins below
it.

## Processes

Stopping a turn interrupts a command still in its default wait. Processes
already in the background keep running until they finish, the model stops them
with `process`, or you switch conversations or exit Jecode (which stops all
supervised processes automatically). See [Processes](TOOLS.md#processes) for
completion and continuation rules.

## Reading and scrolling

Page Up and Page Down move by about a page; the mouse wheel moves three rows.
Alt+Home jumps to the beginning and Alt+End returns to the latest output. Up and
Down edit the draft, not the conversation.

Scrolling up stops the view from following new output, so answers and tool
results can arrive without moving the page you are reading. The lower composer
rule shows how many rows are below you and adds `new` when output arrives.
Scroll to the end, press Alt+End or send a message to follow again.
Esc never moves the view.

Use [`/copy`](COPY_AND_EXPORT.md#copy) to copy answers. Your terminal's own
scrolling shortcuts take precedence over Jecode's.

When you resize the terminal, the composer and panels adapt at once and the
conversation reflows after a short pause, without interrupting typing or the
agent. Until each block is wrapped again it stays on the page, shortened to the
new width; rewrapping starts from the end of the conversation. If you were
reading older content, the view stays anchored to the same text until the
last row fits on the page. Jecode then follows new output again.

When you resume a long conversation, Jecode lays out the newest messages
first. If you scroll back to rows that aren't ready yet, the view moves
when they become available. You don't need to scroll again. Alt+End cancels
pending scroll requests and returns to the latest output.

Long completed responses are laid out incrementally alongside new streaming
output. Below two rows or columns, drawing pauses until the terminal grows again.

## Quit

Ctrl+Q quits at once when nothing is running. While a turn, a background process
or a collaborator is running, it asks first, under **Quit · work is running**,
listing what will be stopped. Enter or a second Ctrl+Q stops the work and quits;
Esc or Ctrl+C cancels. `/exit` quits once the current turn completes; if the turn
stops or fails, it returns as a draft instead. Ctrl+C never quits.

On exit, Jecode restores the terminal. If the conversation has messages and
was saved, Jecode prints only the command to resume it:

```text
jecode resume GJG3XS
```

An empty conversation leaves no output. If saving fails, Jecode reports the
error instead of printing a resume command.

## Terminal compatibility

- The TUI needs a VT-compatible terminal. If it cannot start, use a single prompt.
- The TUI sets the tab or window title to `Jecode` and restores the previous
  title when it exits, where the terminal supports this. Unix sessions inside
  Windows Terminal keep their title because that host lacks the title
  save/restore stack. Single prompts and pipes leave the title unchanged.
- Colors are 24-bit, or the 256-color palette on a Linux terminal that does
  not declare 24-bit support; see [Theme](../development/TUI_THEME.md).
  `NO_COLOR` is ignored. Cells without a surface keep your terminal's own
  background. The `appearance.theme` setting (changed with
  `jecode settings set theme <auto|dark|light>`) chooses inks for dark or light
  terminals; `auto` follows the terminal's reported background and assumes dark
  without a reply.
- Bold, italics, underline, strikethrough, emoji and wide characters depend on
  your terminal and font.
- Some shortcuts may be captured by your terminal or operating system first.
- On Unix, terminals with bracketed paste keep multiline pastes separate from
  typed keys. On Windows, an Enter pressed immediately after a paste can be taken
  as part of the paste; press Enter again to send.
