# Jecode

Jecode is a coding agent for your terminal. Choose a model, describe a task,
and let it read your project, edit files, run commands and check
the result. Tool cards and diffs show the work as it happens.

![Jecode running in Windows Terminal, with its startup screen, composer and model status](https://raw.githubusercontent.com/giovannijecha/jecode/c1b5a89e2295c772498b97457e4322c0356983f1/docs/images/jecode-startup.png)

*Jecode 0.11.2 in Windows Terminal with GPT-6.2 Sol selected.*

## Install

Install with Node.js 22 or later and npm.

**Linux and macOS**

```sh
npm install -g @giovannijecha/jecode
jecode --version
```

**Windows (PowerShell)**

```powershell
npm.cmd install -g @giovannijecha/jecode
jecode.cmd --version
```

The package includes native executables for Windows x64, Linux x64 and macOS
on Apple silicon. On macOS, use the ARM64 build of Node.js. Check [system requirements](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PLATFORMS.md#supported-versions)
for minimum OS versions, libraries and Node.js support. The launcher needs
Node.js; a standalone build does not.
If PowerShell finds two versions, see
[Existing standalone installations](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INSTALLATION.md#existing-standalone-installations).

## First task

Run `jecode` in your project, or `jecode.cmd` in PowerShell. Open `/settings`,
choose **Providers**, then connect an OpenRouter, OpenAI or Anthropic API key
or sign in with ChatGPT. Select a model. A Claude subscription compatibility
route is also available; read the
[provider caveat](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PROVIDERS.md#claude-account).
API keys use API billing separately from subscription plans.

Type a task and press Enter. Esc stops a turn, Ctrl+Q quits, and `jecode resume`
continues saved work. `/help` or F1 lists commands and shortcuts. See the
[terminal guide](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INTERFACE.md).

Type `$` to choose a personal skill or `@` to browse project files. References
appear as editable cards in the composer; Tab on a reference reopens its
selector. See [Reference skills and files](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INTERFACE.md#reference-skills-and-files).
Use [project instructions](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PROJECT_INSTRUCTIONS.md)
to set `AGENTS.md` rules for a workspace, a project or a specific directory.

The default permission level is Workspace; see [Permissions](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PERMISSIONS.md)
for command confinement, approvals and platform limits. Read
[Security](https://github.com/giovannijecha/jecode/blob/main/SECURITY.md) for data
sent to providers and local credential storage.

## Update or remove

Read the [release notes](https://github.com/giovannijecha/jecode/blob/main/CHANGELOG.md)
before updating: this build resumes only conversations in its current format
and leaves unsupported files unchanged. `jecode update --check` reports whether
a newer release is published, `jecode update` updates the running installation
through npm or Volta, and `jecode uninstall` removes that installation while
keeping your settings and conversations. In PowerShell, use `jecode.cmd`
for these commands. The
[installation guide](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INSTALLATION.md#update-jecode)
covers updates, removal and existing standalone installations.

The [project README](https://github.com/giovannijecha/jecode#readme) and
[documentation index](https://github.com/giovannijecha/jecode/blob/main/docs/README.md)
cover the full workflow and references.
