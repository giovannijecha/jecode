# Terminal interface

Running `jecode` in an interactive terminal opens the fullscreen interface
(TUI). It shows one conversation above a composer where you type, and keeps
working while you read, type or open menus. Every key is listed in
[Commands and keys](../reference/COMMANDS.md).

## The screen

From top to bottom:

- **The conversation.** Your sent messages start at the left edge, in muted
  italics on a full-width background. A `●` marks the first line of each
  reply. The text starts two cells in, including on wrapped lines.
  [Trace rows](TOOL_ACTIVITY.md) start with `↳`.
- **The composer.** Your draft between two horizontal rules. Menus open here.
- **The footer.** The active [mode](MODES.md) and working directory on the
  left; the model, effort and context on the right.

### Startup screen

On first launch, follow [provider setup](PROVIDERS.md#connect-in-the-tui).
After setup, a new conversation opens on the empty composer. Type a task,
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

Type `$` to choose one of your [personal skills](SKILLS.md), or `@` to choose a
file in the working directory. A sigil opens its selector only when you type it
as a word of its own: at the start of the draft or after a space or line break,
with nothing directly after it. Anywhere else, and in anything you paste, `$`
and `@` stay ordinary characters, so `a@b.com`, `US$5`, `\$HOME` and pasted
code are never touched, and a slash command's arguments never open a selector.

Each selector has its own filter. While you filter, your draft stays hidden,
including the sigil. Digits filter even a short list.

| Key | Skills | Files |
| --- | --- | --- |
| Typing | Filter by name and description | Filter by name and path below the folder shown |
| Up, Down | Move | Move |
| Enter or Tab | Insert `$name` | Open a folder, or insert `@path` for a file |
| Backspace with an empty filter | Nothing | Go to the parent folder, stopping at the working directory |
| Esc | Cancel | Cancel |

Choosing writes the reference where the sigil stood and returns to the draft.
A trailing space is added when needed; replacing a reference preserves following
punctuation and line breaks. The text around it and any
attachments stay where they were, and nothing is sent. With no matching row,
Enter and Tab do nothing. Esc returns the draft exactly as it was when the
selector opened, sigil included; that is also how to type a literal `$` or `@`
at the start of a word, as in `$HOME`: press Esc and keep typing. Text entered in
the filter is discarded when you cancel.

To change a reference, put the caret at either end and press Tab. Its selector opens
with the reference as the filter, and your choice replaces it. Tab on a lone `$`
or `@` reopens its selector. Elsewhere in a draft, Tab does nothing.

References appear in the composer and sent messages as neutral chips on the same
surface as image and file attachments, with their `$` or `@` prefix and no number.
Each chip is one element: Left and Right cross it whole, Backspace just after it
or Delete just before it removes the whole reference, and word and row movement
never stop inside it. Chips stay on one row; long labels shorten with `…` only on
screen. Saved messages and model requests keep the complete reference without
visual padding or shortening.

Typing or pasting beside a chip adds a space where needed to preserve its value.
Deleting its only separator from neighboring text moves the caret across the
separator instead. A reference typed by hand stays plain and editable until a
space, movement or sending ends its word. Chosen, pasted and restored
references become chips immediately. A lone `$` or `@` stays plain.

### Browse files

The file selector starts at the working directory and lists the folder's
entries, folders first, each group by name. The title shows where you are, such
as `Files · jecode/src/tui`. Listings follow the agent's `list` tool: hidden
entries, Git-ignored entries and `.git` are left out, and links are listed, marked
`link`, but never opened or searched. Returning to a folder you came from
restores its filter and selection; otherwise the folder you left stays selected.

A filter matches file and folder names, then paths, anywhere below the folder
shown; it does not search file contents. Rows show the path from that folder, so
files with the same name are told apart. The search runs in the background, so
the selector stays responsive in large repositories: the count reads
`searching` until it finishes, and one search covers at most 20,000 entries.
Open a folder to narrow a larger tree. Changing folders, or the conversation,
discards results that were still arriving; changing the filter only ranks what
was found.

You can type or paste a path with `/` or `\` separators, with or without quotes
or a leading `./`. A path to an existing file or folder inside the working
directory leads the list even when listings hide it, as an explicit path does for
the file tools; nothing outside the working directory is offered. Absolute paths
can reach the working directory through an external alias of its root. Linked
folders inside it are never traversed. References use the stored spelling of each
name, including a link's own alias. A file removed
while you browse is reported and dropped from the list, a folder that cannot be
read says so, and Backspace returns to its parent. Your draft is never affected.

### What a reference means

A reference is text in your message. Choosing one attaches, copies and reads
nothing.

- `$name` asks for that skill explicitly. The model reads it as `skill:name` and
  applies it to your request; see [Personal skills](SKILLS.md#ask-for-a-skill).
- `@path` names a file by its path from the working directory, with `/`
  separators. A path with a space, a quote, a bracket or another character that
  would end or blur the word, or one ending in `.`, is written in quotes:
  `@"docs/my notes.md"`, with `\"` and `\\` escaped inside. The model reads the
  file with its file tools when your request needs it, page by page and under
  your current [mode](MODES.md).

Unlike an [attachment](ATTACHMENTS.md), a reference takes no snapshot: the model
sees the file as it is when it reads it. References stay as you wrote them in
queued and paused messages, saved drafts and resumed conversations. You can
also type them by hand in the TUI or a single prompt; a `$` or `@`
word that names no skill or file reads as ordinary text.

## While the agent works

Follow the current activity after the latest message. `Waiting for model`
means the request is in progress; `Thinking` indicates a signal from the
provider. A `↳` row shows a running tool. Elapsed time and the interrupt key
appear on the right when space permits. You can keep editing the draft.

- **Add a message.** Press Enter to queue it. The upper composer rule shows
  `Queued`. The agent receives it before its next model request. Only
  one message can wait at a time.
- **Take it back.** Press Up in an empty composer to edit the pending message,
  unless the agent has already accepted it.
- **Stop.** Press Esc or Ctrl+C in the composer. If a menu is open, close it
  first. Stopping a turn keeps your draft; send a new message to continue.
- **Use menus.** `/settings`, `/model` and `/effort` open immediately; changes
  for this conversation apply from the next turn. `/copy`, `/process`,
  `/agents`, `/todo` and `/mode` also run immediately. `/new`, `/resume`,
  `/export` and `/exit` wait until the turn completes and any open menu
  closes. If the turn stops or fails, they return as a draft and do not run.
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

Open [`/agents`](COLLABORATION.md#watch-in-the-tui) to check open assignments.
Questions from the agent open over the composer. See
[Questions and plans](QUESTIONS_AND_PLANS.md).

## Notices

Short notices appear on the composer rules or just above them, not in the
conversation. A queued draft takes priority on the upper rule and your reading
position on the lower one.

- **Results** such as a copy confirmation clear after five seconds or when
  you edit the draft.
- **Warnings** appear in amber and clear after ten seconds or when you edit
  the draft. Moving the cursor does not dismiss them.
- **Errors** appear in red and stay until the next submission. They can include
  a recovery action, such as opening `/settings` to replace a rejected API key.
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
level, cancelling a pending confirmation first. Secret fields mask your input.

In `/model`, start with the current provider's models. Tab lets you choose a
configured provider. Press Enter on a model to choose its effort. In
`/settings`, digits 1–5 select from the unfiltered list. On **Model & effort**,
Tab goes straight to the default effort. **Context** groups the
compaction threshold and Claude cache retention. See
[Configuration](../reference/CONFIGURATION.md).

From a sheet that Ctrl+G opened, a command that opens another sheet shows it
over your draft; Esc returns to the **Commands** sheet one level at a time, and
a choice returns you to the composer. `/new` and `/resume` carry your draft into
the conversation they open; a resumed conversation's own saved draft joins below
it.

## Processes

`/process` lists running processes first, then recent ones. It opens even
during a turn. Use Ctrl+G to reach it without disturbing a draft.

- Type to filter the list. Press Enter to open the saved output directly
  below the selected command, or use `/process ID` directly. Tab switches
  between **Output** and **Errors**. Scroll with Up/Down, the page keys or
  the mouse wheel. Home jumps to the start and End follows new output.
  Reading a log never advances the model's output cursors.
- Press Ctrl+D on a running process or enter `/process stop ID` to request a
  stop. Enter confirms; Esc or Ctrl+C cancels. Esc then goes back from the
  output to the list and from the list to your draft.

Outside the panel, stopping the turn interrupts a command still in its default
wait. Processes already in the background keep running. Check `/process` for
live state, including a root that has exited while descendants keep running.
See [Processes](TOOLS.md#processes) for completion and continuation rules and
[live alerts](TOOLS.md#live-process-alerts) for watching output.

### Legacy launches

To stop an application launched with `persistent` by an older version, resume
its original conversation. Open `/process` and look for the `Legacy ·` prefix.
Only legacy launches with an active guardian appear. Save your work in the
application, then enter `/process stop ID` with the ID from the list and confirm
with Enter. Ctrl+D followed by Enter also works. If the entry disappears or its
command changes, the confirmation no longer applies. These entries have no
saved output. The model's `process` tool cannot list, poll or stop them.

Switching conversations or quitting Jecode does not stop legacy launches.
[Deleting the original conversation](SESSIONS.md#delete-a-conversation) does.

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
  background. The `appearance.theme` setting, or
  `/settings` › **Theme**, chooses inks for dark or light terminals; `auto`
  follows the terminal's reported background and assumes dark without a reply.
- Bold, italics, underline, strikethrough, emoji and wide characters depend on
  your terminal and font.
- Some shortcuts may be captured by your terminal or operating system first.
- On Unix, terminals with bracketed paste keep multiline pastes separate from
  typed keys. On Windows, an Enter pressed immediately after a paste can be taken
  as part of the paste; press Enter again to send.
