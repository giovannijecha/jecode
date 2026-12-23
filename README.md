# Jecode

[![CI](https://github.com/giovannijecha/jecode/actions/workflows/CI.yml/badge.svg)](https://github.com/giovannijecha/jecode/actions/workflows/CI.yml)

Jecode is a coding agent for your terminal. You describe a task; the model you
choose can inspect your project and, in Full mode, edit files and run commands.
You can follow each step and control which tools are available.

It is a single native executable written in Rust, without third-party Rust
crates. Connect an OpenRouter, OpenAI or Anthropic API key, or sign in with
your ChatGPT account. A Claude subscription compatibility route is also
available; read the [provider caveat](docs/usage/PROVIDERS.md#claude-account).

![Jecode running in Windows Terminal, with its startup screen, composer and model status](docs/images/jecode-startup.png)

*Jecode 0.11.2 in Windows Terminal with GPT-6.2 Sol selected.*

## Install

Jecode supports only Windows x64 and Linux x64. Install with Node.js 22 or
later and npm. Check [Platform support](docs/usage/PLATFORMS.md)
for verification status, minimum OS versions and Node.js support.

**Linux**

```sh
npm install -g @giovannijecha/jecode
jecode --version
```

**Windows (PowerShell)**

```powershell
npm.cmd install -g @giovannijecha/jecode
jecode.cmd --version
```

The npm command launches a bundled native executable. It needs Node.js to
start; the standalone executable does not. To build and install from source,
see [Installation](docs/usage/INSTALLATION.md). The guide also covers updates,
removal, and [identifying which installation runs](docs/usage/INSTALLATION.md#existing-standalone-installations).

## First task

1. Open a terminal in the project you want to work on and run `jecode`.
   For an npm installation in PowerShell, run `jecode.cmd`.
2. Connect a provider: type `/settings`, choose **Providers**, then either
   **API keys** → **OpenRouter**, **OpenAI API** or **Anthropic API** and paste
   that provider's key. **Credentials** offers ChatGPT sign-in and the
   documented Claude compatibility route.
3. Choose a model and a default [mode](docs/usage/MODES.md) during initial
   setup. Choose **Inspect** to explore the project. **Full** lets the model
   edit files and run commands as your OS user, even outside the project.
4. Type a task such as *"Explain how this project starts"* and press Enter.

Instead of steps 2 and 3, you can run `jecode setup` for a guided prompt.

To continue later, run `jecode resume` from the same directory. Press Ctrl+Q to
quit, and `/help` or F1 for commands and common shortcuts.

## Work in your project

In **Full**, try a request such as *"The tests in `src/parser` fail since the
last change. Find out why and fix it."* The agent works in the same window:

- each file it reads, search it runs and command it executes appears as a compact
  card, and edits appear as diffs;
- you can keep typing to add instructions, which it picks up before its next
  step, or press Esc to stop it;
- `/mode` shows or changes the conversation's mode; `/new` uses your saved
  default and resume restores the conversation's own mode;
- `/` lists commands as you type, and Ctrl+G opens them without touching your
  draft;
- `$` picks one of your personal skills and `@` a project file, written into the
  message as references the agent reads when it needs them; see
  [Reference skills and files](docs/usage/INTERFACE.md#reference-skills-and-files);
- Auto, Dark and Light themes keep your terminal's own background;
- long conversations keep their original history available after compaction;
  see [Long-running work](docs/usage/LONG_WORK.md);
- `/todo` shows the agent's [plan](docs/usage/QUESTIONS_AND_PLANS.md#plans),
  including tasks that are waiting or blocked;
- `/process` lets you inspect and stop [running commands](docs/usage/INTERFACE.md#processes).
  They can keep running between turns, but stop when you switch conversations
  or quit Jecode.

When you quit, Jecode prints a summary and the command to continue later:

```text
>_ jecode closed · 3 prompts · 12 tools · 4m 12s
   jecode resume 1793721600123-4812-0
```

You can also run one task without the fullscreen interface, pipe data into it,
or manage Jecode from your shell; see [Command line](docs/usage/CLI.md):

```sh
jecode "Explain the structure of this project"
git diff | jecode "Review this diff"
jecode resume --last --mode full "Now add the missing test"
jecode doctor
jecode update
```

## Learn more

- [Providers](docs/usage/PROVIDERS.md): account setup, usage and provider-specific
  compatibility limits.
- [Terminal interface](docs/usage/INTERFACE.md): sending, queueing, stopping and
  reading the agent's work.
- [Inspect and Full](docs/usage/MODES.md): tools, defaults and limits.
- [Project instructions](docs/usage/PROJECT_INSTRUCTIONS.md): set rules in
  `AGENTS.md` for a workspace, a project or a specific directory.
- [Collaborating agents](docs/usage/COLLABORATION.md): follow parallel work in
  the same project with `/agents`, with or without Git.
- [Documentation index](docs/README.md): every guide and reference.

## Status

Jecode is experimental. The [release notes](CHANGELOG.md) track changes to
commands, settings and storage. Jecode resumes conversations saved in its
current format and preserves files from older formats. See
[Sessions](docs/usage/SESSIONS.md) for recovery and upgrade behavior.

CI builds Jecode and runs terminal fixtures on Windows x64 and Linux x64.
Both platforms have recorded live-provider use. See
[Platform support](docs/usage/PLATFORMS.md) for requirements and coverage.

The [performance measurement guide](docs/development/PERFORMANCE.md) explains
how to measure Jecode's components and compare agent runs. The
[report index](docs/reports/README.md) lists dated results and their scope.

## Privacy and security

Jecode sends your conversation, including file contents and command output the
agent has read, to the provider you select. See [Security](SECURITY.md) for
credential storage, local data and how to report a vulnerability.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and
[Development and testing](docs/development/TESTING.md).

Jecode is released under the [MIT license](LICENSE).
