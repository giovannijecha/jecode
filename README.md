# Jecode

[![CI](https://github.com/giovannijecha/jecode/actions/workflows/CI.yml/badge.svg)](https://github.com/giovannijecha/jecode/actions/workflows/CI.yml)

Jecode is a terminal coding agent for Windows x64 and Linux x64. Start it in a
project and ask a model to trace a bug, explain a decision or implement a fix.
Choose **Inspect** for analysis or **Full** to let it edit files and run commands
as your operating-system user. Both modes send requests to a provider.

The agent is one native Rust executable with no third-party Rust crates.
The guides on this branch describe the source here. A published package may
have a different interface; check [release notes](CHANGELOG.md) or
[build from source](docs/usage/INSTALLATION.md#build-and-install-from-source).

## Install

Install with Node.js 22 or later and npm. Check [Platform support](docs/usage/PLATFORMS.md)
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

1. Open a terminal in a project you can share with your provider. Run
   `jecode`. For the npm launcher in PowerShell, use `jecode.cmd` in place
   of `jecode` throughout this guide, including in the printed resume command.
2. Follow setup. Use an OpenRouter, OpenAI or Anthropic API key, or sign in
   with ChatGPT. Before using a Claude subscription, read the
   [compatibility caveat](docs/usage/PROVIDERS.md#claude-account).
3. Choose a model and effort, then select **Inspect** as the default mode.
4. Type *How does this project start? Show me the entry point and any tests
   that cover it.* Press Enter. The `↳` rows show tool activity. Check the
   files the answer points to.

If setup fails, run `jecode doctor` in your shell and see
[provider troubleshooting](docs/usage/PROVIDERS.md#troubleshooting).

## Work in your project

| To… | Use… |
| --- | --- |
| Make a change after inspecting the code | `/mode` → **Full**. This is not a sandbox: commands can affect files outside the project. |
| Open commands without replacing a draft | Ctrl+G. Type `/` in an empty composer to enter a command with arguments. |
| Reference a file or a personal skill | Type `@` or `$`. [References](docs/usage/INTERFACE.md#reference-skills-and-files) name material; they do not paste it into the prompt. |
| Add a correction while the model works | Press Enter to queue one follow-up. While it says `Queued`, press Up in an empty composer to take it back. |
| Interrupt work or inspect a process | Esc in the composer stops the turn. Use `/process` to view output or request a stop. |
| Continue later | Ctrl+Q quits. For a saved conversation, run the printed `jecode resume CODE` in the same folder. |

After setup, use a prompt or pipe for a single request without the fullscreen
interface. The second example sends your unstaged Git diff to the provider.
See [Command line](docs/usage/CLI.md).

```sh
jecode --mode inspect "Explain how this project starts"
git diff | jecode --mode inspect "Review this diff"
```

After the first example, Jecode prints `jecode resume CODE` to stderr if
stdin, stdout and stderr are all terminals. Pipes, redirection and `--json`
suppress that line. In the same folder, run the printed command to open the
conversation in the TUI. To continue a TUI conversation with a single prompt,
quit and append a message to its printed command: `jecode resume CODE "Show the tests"`.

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
