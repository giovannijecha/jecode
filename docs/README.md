# Jecode documentation

For a first task, follow the [quick start](../README.md#first-task). These
guides describe the source on this branch. Run Jecode in the project you want
to work on; run Cargo and repository scripts from the Jecode source root.

| I want to… | Start here |
| --- | --- |
| Read code without allowing commands | [Inspect](usage/MODES.md#inspect) |
| Change one conversation or set a default | [Configuration](reference/CONFIGURATION.md#change-settings) |
| Find a command or keyboard shortcut | [Commands and keys](reference/COMMANDS.md) |
| Give the model project rules or a reusable procedure | [Project instructions](usage/PROJECT_INSTRUCTIONS.md) or [personal skills](usage/SKILLS.md) |
| Recover work after an interruption | [Saved conversations](usage/SESSIONS.md) |
| Understand the design before changing it | [Design decisions](development/ARCHITECTURE.md#design-decisions) |

For project policies, see [Contributing](../CONTRIBUTING.md),
[Security](../SECURITY.md) and the [Code of conduct](../CODE_OF_CONDUCT.md).
Check [platform support](usage/PLATFORMS.md) for verified behavior on your host
and the [release notes](../CHANGELOG.md) for changes between versions.

## Get started

User guides in `usage/`:

| Guide | Covers |
| --- | --- |
| [Installation](usage/INSTALLATION.md) | Installing, building, updating and uninstalling. |
| [Platform support](usage/PLATFORMS.md) | System requirements, verification status and platform limitations. |
| [Providers](usage/PROVIDERS.md) | API keys, ChatGPT sign-in and the Claude account compatibility route. |
| [Terminal interface](usage/INTERFACE.md) | Sending, queueing, stopping, reading and quitting. |
| [Command line](usage/CLI.md) | Single prompts, pipes, run options, management commands, JSON output and exit codes. |

## Work with Jecode

Task guides in `usage/`:

| Guide | Covers |
| --- | --- |
| [Inspect and Full](usage/MODES.md) | Choose a mode, set the default and check what the model can do. |
| [Project instructions](usage/PROJECT_INSTRUCTIONS.md) | Where to put `AGENTS.md` files and when they apply. |
| [Personal skills](usage/SKILLS.md) | Reusable procedures in `~/.jecode/skills`. |
| [Tools](usage/TOOLS.md) | Files, search, commands, processes, web and browser. |
| [Tool activity](usage/TOOL_ACTIVITY.md) | Reading Trace rows and finding process output. |
| [Saved conversations](usage/SESSIONS.md) | Resuming, recovering and deleting conversations. |
| [Attachments](usage/ATTACHMENTS.md) | Files and clipboard images. |
| [Collaborating agents](usage/COLLABORATION.md) | Parallel assignments in the same project, reports and review. |
| [Questions and plans](usage/QUESTIONS_AND_PLANS.md) | Answering questions and following the agent's plan in `/todo`. |
| [Copy and export](usage/COPY_AND_EXPORT.md) | Copying answers and saving conversations as JSON. |
| [Temporary files](usage/TEMPORARY.md) | Each conversation's working area and its cleanup. |
| [Long-running work](usage/LONG_WORK.md) | Retries, the context meter, compaction summaries and original history. |

## Reference

Lookup pages in `reference/`:

| Reference | Contents |
| --- | --- |
| [Configuration](reference/CONFIGURATION.md) | Settings, `config.json`, environment variables and proxies. |
| [Files Jecode keeps](reference/FILES.md) | The Jecode home, `JECODE_HOME`, local directories and locks. |
| [Commands and keys](reference/COMMANDS.md) | Slash commands, keyboard controls and `jecode` shell commands. |
| [Tool reference](reference/TOOL_REFERENCE.md) | Exact tool arguments, defaults and limits. |
| [Command language](reference/SHELL.md) | Syntax and built-ins of the `bash` tool. |
| [Markdown display](reference/MARKDOWN.md) | How answers are formatted in the terminal. |

## Development

Contributor procedures and implementation details in `development/`:

| Reference | Contents |
| --- | --- |
| [Architecture](development/ARCHITECTURE.md) | Modules, request lifecycle, storage and native boundaries. |
| [Development and testing](development/TESTING.md) | Toolchain, checks, fixtures, terminal-host checklist and CI. |
| [TUI theme](development/TUI_THEME.md) | Colour tokens, grid and drawing rules. |
| [Performance measurement](development/PERFORMANCE.md) | Measurement rules and reproducible probes. |
| [Benchmark native readiness](development/BENCHMARK_NATIVE_READINESS.md) | Offline checks of staged agent, ACP, crypto and certificate readiness. |
| [Context checks](development/CONTEXT_CHECKS.md) | Offline replay and the limits of context screening. |
| [OpenAI backend](development/OPENAI.md) | API-key and ChatGPT account authentication and Responses translation. |
| [Anthropic backend](development/ANTHROPIC.md) | API-key and Claude account authentication and Messages translation. |
| [OpenRouter backend](development/OPENROUTER.md) | Catalog, automatic routing, streaming, caching and verification. |

## Maintainers

Operations in `maintainers/` that require maintainer accounts or permissions:

| Runbook | Contents |
| --- | --- |
| [Releasing](maintainers/RELEASING.md) | Preparing, verifying and publishing native and npm release artifacts. |

## Reports

The [performance measurement guide](development/PERFORMANCE.md) covers probes
and task comparisons. The reports give the workload and the recorded build and
host details.

| Report | Contents |
| --- | --- |
| [Report index and rules](reports/README.md) | Metadata, snapshot policy and how procedures link to evidence. |
| [Agent benchmarks, November 2026](reports/AGENT_BENCHMARK_2026-11.md) | Historical comparisons, methods, quality misses and per-run CSV. |
| [Context screening, November 2026](reports/CONTEXT_SCREENING_2026-11.md) | Offline replay, live screens and review checks on earlier builds. |
| [Historical performance results](reports/PERFORMANCE_RESULTS.md) | Dated transport, UI, parsing, file-edit and storage measurements. |
