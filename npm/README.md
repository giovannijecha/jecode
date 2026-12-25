# Jecode

Jecode is a terminal coding agent. Use **Inspect** to ask questions about a
project without allowing edits or commands. In **Full**, the model can also
edit files and run commands as your operating-system user, even outside the
project. Both modes send requests to your provider.

## Install

Install with Node.js 22 or later and npm on Windows x64 or Linux x64.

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

The package includes native executables for these two platforms only.
Check [system requirements](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PLATFORMS.md#supported-versions)
for minimum OS versions, libraries and Node.js support. The launcher needs
Node.js; a standalone build does not.
If PowerShell finds two versions, see
[Existing standalone installations](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INSTALLATION.md#existing-standalone-installations).

## First task

Run `jecode` in your project. In PowerShell, use `jecode.cmd` for all commands,
including the printed resume command. Follow setup to connect an OpenRouter,
OpenAI or Anthropic API key or sign in with ChatGPT. Before using a Claude
subscription, read the
[provider caveat](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PROVIDERS.md#claude-account).
API keys use API billing separately from subscription plans.

Choose a model, effort and default [mode](https://github.com/giovannijecha/jecode/blob/main/docs/usage/MODES.md).
Start with **Inspect**, type *How does this project start?* and press Enter.
Esc in the composer stops a turn, Ctrl+Q quits, and the printed
`jecode resume CODE` reopens a saved conversation in the same directory.
Use `/` or Ctrl+G for commands. See the
[terminal guide](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INTERFACE.md).

Type `$` to choose a personal skill or `@` to browse project files. References
appear as single elements in the composer; Tab on a reference reopens its
selector. See [Reference skills and files](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INTERFACE.md#reference-skills-and-files).
Use [project instructions](https://github.com/giovannijecha/jecode/blob/main/docs/usage/PROJECT_INSTRUCTIONS.md)
to set `AGENTS.md` rules for a workspace, a project or a specific directory.

Without a saved mode, Jecode uses Inspect. Read
[Security](https://github.com/giovannijecha/jecode/blob/main/SECURITY.md) for data
sent to providers and local credential storage.

## Update or remove

Read the [release notes](https://github.com/giovannijecha/jecode/blob/main/CHANGELOG.md)
before updating: this build resumes only conversations in its current format
and leaves unsupported files unchanged. `jecode update --check` reports whether
a newer release is published, `jecode update` updates the running installation
through npm or Volta, and `jecode uninstall` removes that installation while
keeping your settings and conversations. The
[installation guide](https://github.com/giovannijecha/jecode/blob/main/docs/usage/INSTALLATION.md#update-jecode)
covers updates, removal and existing standalone installations.

The [project README](https://github.com/giovannijecha/jecode#readme) and
[documentation index](https://github.com/giovannijecha/jecode/blob/main/docs/README.md)
cover the full workflow and references.
