# Commands and keys

The complete list of slash commands and keyboard controls in the TUI, and of
the `jecode` shell commands.

## Slash commands

Type `/` to filter the command list or press Ctrl+G to open the same list
without changing your draft (see [Keys](#keys)). An unrecognized command is
not sent to the model, and its text remains available in the draft.
**During a turn** says what happens if you run a command while the agent is
working: *now* runs it immediately, *opens* shows the menu at once and applies
conversation changes from the next turn, *waits* queues it until the turn
completes and any open menu closes. If the turn stops or
fails, a waiting command returns to the composer as a draft, or stays `Paused`,
and does not run. The Ctrl+G sheet never queues: commands that wait stay
listed in dim text marked `after this turn` and cannot be selected.

### Conversation

| Command | Purpose | During a turn |
| --- | --- | --- |
| `/new` | Start a new conversation with your saved defaults. Alias: `/clear`. | Waits |
| `/resume [CODE\|ID]` | Open a saved conversation from this folder, or delete one. See [Saved conversations](../usage/SESSIONS.md). | Waits |
| `/export` | Save the conversation as a JSON file in the working directory. | Waits |
| `/copy` | Copy the latest answer or one of its code blocks or quotes. See [Copy and export](../usage/COPY_AND_EXPORT.md). | Now |
| `/exit` | Quit after pending work completes. Alias: `/quit`. | Waits |

### Model

| Command | Purpose | During a turn |
| --- | --- | --- |
| `/model [ID]` | Choose a model and effort for this conversation. Tab opens the provider list. An ID targets a model on the current provider. | Opens |
| `/effort [NAME]` | Choose the reasoning effort for this conversation. | Opens |
| `/mode [inspect\|full]` | Choose Inspect or Full for this conversation. See [Modes](../usage/MODES.md). | Now |

An unknown command reports an error, with a suggestion when the name is close to
a real one. [Project instructions](../usage/PROJECT_INSTRUCTIONS.md) load
automatically from `AGENTS.md` files. Saved defaults and provider credentials
are configured from the command line (`jecode setup`, `jecode settings`,
`jecode providers`); see [Configuration](CONFIGURATION.md).

## Keys

### Composer

| Key | Action |
| --- | --- |
| Enter | Send the draft, or queue it for the next turn while the agent works. |
| Ctrl+T | Steer the active turn with the queued message before the next model request. |
| Ctrl+J | Insert a newline. Shift+Enter and Alt+Enter also work when the terminal reports them. On Linux, Jecode requests these keys through the keyboard protocol supported by terminals such as kitty, Ghostty and WezTerm. |
| Left, Right | Move by character, crossing attachments and folded pastes whole. |
| Ctrl+Left, Ctrl+Right | Move by word. |
| Up, Down | Move between rows of the draft. In an empty composer, Up takes back the pending message. |
| Home, End, or Ctrl+A, Ctrl+E | Go to the start or end of the line. |
| Ctrl+Home, Ctrl+End | Go to the start or end of the draft. |
| Backspace, Delete | Delete a character, a whole attachment or a folded paste. |
| Ctrl+Backspace, Ctrl+Delete, Ctrl+W | Delete a word, when the terminal reports the shortcut. |
| Ctrl+U | Delete to the start of the line. |
| Alt+V, or Ctrl+V on Linux | Attach an image from the clipboard. On Windows, Ctrl+V stays your terminal's text paste. |
| `/` | Open the command list; Up/Down select, Tab completes, Enter accepts the selected full command and runs or queues it. Use it to type arguments; commands with arguments keep their typed text. |
| Ctrl+G | Open **Commands** from the composer, even during a turn. Type to filter, Enter to run, Esc to go back. `/new` and `/resume` carry your draft into the conversation they open; a resumed conversation's own saved draft joins below it. |

### Conversation and work

| Key | Action |
| --- | --- |
| Esc, Ctrl+C | Cancel the current confirmation or close a menu or panel. In the composer, stop the running turn without clearing your draft. |
| Ctrl+Q | Quit, asking first while work is running. |
| Page Up, Page Down, mouse wheel | Scroll the conversation. |
| Alt+Home, Alt+End | Jump to the beginning, or return to the latest output. |

Without a Home or End key, scrolling to the end with the wheel or sending a
message also returns to the latest output.

### Menus and panels

| Key | Action |
| --- | --- |
| Up, Down, Enter | Move and choose. |
| Typing | Filter the list, even when it has only a few options. |
| Tab | In the model list, choose another configured provider. |
| Esc, Ctrl+C | Go back or close. |
| Ctrl+D | In `/resume`, mark a conversation for deletion (Enter confirms and Esc cancels). |

## Command line

Run these in a terminal, outside a conversation. Every command accepts `-C DIR`
and `-h`/`--help`; `--json` prints one JSON document where listed below. See
[Command line](../usage/CLI.md) for the grammar, run options and exit codes.

| Command | Options | Effect |
| --- | --- | --- |
| `jecode [PROMPT]` | run options | Open the TUI or run one task. |
| `jecode resume [--last \| SESSION_ID] [PROMPT]` | run options | Continue by [short code or full ID](../usage/SESSIONS.md#session-codes); with a prompt or piped stdin, send one message and exit. |
| `jecode setup` | | Guided provider, account, model and mode configuration. |
| `jecode settings [show]` | `--json` | Show every saved default and where it is saved. |
| `jecode settings get KEY` | `--json` | Print one saved default. |
| `jecode settings set KEY VALUE` | `--provider ID` (for `model`), `--json` | Change one saved default. |
| `jecode settings path` | `--json` | Print the configuration file and the Jecode home. |
| `jecode providers [list]` | `--json` | Each provider's route, billing and readiness, from saved files only. |
| `jecode providers accounts PROVIDER` | `--json` | List saved account IDs, labels and the active choice without contacting the provider. |
| `jecode providers use PROVIDER ACCOUNT_ID` | `--json` | Activate a saved account; default provider and model are unchanged. |
| `jecode providers login PROVIDER` | `--json` | Save an API key (hidden prompt or piped stdin, checked with the provider), or sign in to a ChatGPT or Claude account. |
| `jecode providers logout PROVIDER` | `--account ACCOUNT_ID`, `--yes`, `--json` | Remove a saved API key, or sign out of the selected account (the active one by default). |
| `jecode models [list]` | `--provider ID`, `--json` | The provider's tool-capable models, with efforts and list prices. |
| `jecode models show ID` | `--provider ID`, `--json` | One model's efforts, prices and known context limits. |
| `jecode sessions [list]` | `--json` | This folder's saved conversations with their codes, full IDs and previews, and any left unchanged. |
| `jecode sessions show SESSION_ID` | `--json` | Read details and messages by code or full ID without opening the conversation. |
| `jecode sessions export SESSION_ID` | `--output PATH` (`-` for stdout), `--json` | Save the `/export` JSON document by code or full ID; an existing file is never replaced. |
| `jecode sessions delete SESSION_ID` | `--yes`, `--json` | Delete as `/resume` does; an open conversation is refused. |
| `jecode skills [list]`, `jecode skills show NAME` | `--json` | Personal skills, or one skill's `SKILL.md`. |
| `jecode doctor` | `--json` | Read-only diagnostics; exit 1 when a check fails. |
| `jecode completions SHELL` | | A completion script for `bash`, `zsh`, `fish` or `powershell`. |
| `jecode update` | `--check`, `--json` | Update this installation, or only report whether one is published. See [Installation](../usage/INSTALLATION.md#update-jecode). |
| `jecode uninstall` | `--yes`, `--json` | Remove this installation; the Jecode home is kept. |

Run options are `--provider`, `--model`, `--effort`, `--mode`,
`--attach` (repeatable) and `--json`. Setting keys are `model`, `effort`,
`mode`, `auto-compact`, `prompt-cache` and `theme`; see
[Configuration](CONFIGURATION.md#change-settings).

### The same capability in each interface

| Capability | TUI | Command line |
| --- | --- | --- |
| Model, effort, mode for a conversation | `/model`, `/effort`, `/mode` | `--provider`, `--model`, `--effort`, `--mode` |
| Saved defaults | — | `jecode settings`, `jecode setup` |
| API keys and accounts | — | `jecode providers` |
| Models | `/model` | `jecode models` |
| Resume, delete | `/resume` | `jecode resume`, `jecode sessions` |
| Export | `/export` | `jecode sessions export` |
| Skills | Type `$name` in a message ([Personal skills](../usage/SKILLS.md#ask-for-a-skill)) | `jecode skills` |
| Diagnostics, update, removal | — | `jecode doctor`, `update`, `uninstall` |

Copying answers (`/copy`) needs the running conversation, so the command line
does not repeat it.
