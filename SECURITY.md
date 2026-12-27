# Security

Security fixes target the current `main` branch. Jecode is under active
development; older revisions have no separate support schedule.

## Report a vulnerability

Use [GitHub's private vulnerability reporting](https://github.com/giovannijecha/jecode/security/advisories/new).
Include the affected revision and operating system, the boundary that was
crossed and a minimal reproduction using synthetic files and credentials. Do not
put security details or real secrets in a public issue or pull request.

The maintainer will assess the report and coordinate a fix and disclosure. There
is no guaranteed response time.

Relevant reports include unintended credential exposure, access to files,
history or attachments outside the documented scope, mode checks that can
be bypassed, and owned processes that are not cleaned up.

## Data sent to providers

Each model request sends the conversation to the selected provider: your
messages, the agent's answers, tool results (including file contents, command
output, fetched web pages and browser snapshots the agent has read), project
instructions and supported attachments.

- **OpenRouter** forwards requests to the model provider it selects.
- **OpenAI** receives requests directly through the Responses API, using your
  API key or ChatGPT account, according to the selected connection.
- **Anthropic** receives requests directly through the Messages API, using your
  API key or a Claude account through a compatibility route; see
  [Providers](docs/usage/PROVIDERS.md#claude-account).

Known credentials are masked in conversation text, tool output, saved
conversations and text exports. Attached images and PDFs are sent as file
content; Jecode does not inspect or redact secrets inside them.

## Credentials

- **OpenRouter, OpenAI and Anthropic API keys** are stored in plain text in
  `~/.jecode/config.json`.
- **ChatGPT and Claude tokens** are stored in plain JSON account records under
  `~/.jecode/accounts/`, readable only by your user: owner-only permissions on
  Unix (directories `0700`, files `0600`), an ACL restricted to the current
  user on Windows. Access tokens
  authenticate requests; refresh tokens are sent only to the issuing provider
  to renew them, and for ChatGPT to revoke them at sign-out. The verified
  ChatGPT ID token stays in the local record.
- Commands the agent runs do not inherit Jecode's registered provider credential
  environment variables. Credentials supplied to Jecode's HTTP adapter travel
  on stdin, not in process arguments.

If you used MCP, `mcp.json` in your Jecode home may still contain tokens and
client secrets. Jecode no longer loads this file or masks credentials from it.
Keep it private. Removing the client does not revoke access: revoke unused
tokens at the issuing service.

If you used LSP, `lsp.json` in your Jecode home may still contain secrets in
language server environment values. Keep it private. Jecode no longer loads
the file or registers those values for masking. It does not migrate or delete
the file or change any installed tools.

## Local data

The [local file reference](docs/reference/FILES.md) lists the Jecode home,
its directories and locks, including the `JECODE_HOME` override. Local data
includes sensitive copies of:

- saved conversations, complete command output and attachment copies;
- temporary files, web responses and browser data;
- named browser profiles under `~/.jecode/browser/profiles/`, which can keep
  cookies and signed-in sessions.

Conversations and command output hold project file contents, including files
Git ignores such as `.env`. Jecode protects the attachment pool before new
imports. New attachment originals, metadata and views use owner-only permissions
on Unix and inherit a DACL restricted to the current account on Windows.
Existing copies are not re-imported or rewritten.

## Boundaries

[Inspect and Full](docs/usage/MODES.md) limit the model's tools, not your own
controls. Without a saved mode or explicit choice, Jecode uses Inspect. It never
switches to Full automatically.

In **Inspect**, local file tools can inspect the launch directory and supported
Jecode references, including authorized attachments. There are no file edits,
command launches or browser controls. Inspect still makes provider requests and
allows web retrieval. URLs and headers can carry sensitive data, and even GET
requests can have side effects. Switching to Inspect does not revoke data
already read, cancel active Full calls or stop running processes. Use `/process`
to stop a process yourself.

In **Full**, tools run with your OS user's access, without a sandbox or
per-action prompts. A command can read other files your account can access,
including local credentials, change files outside the project and contact
services. File-tool path checks, credential masking and removal of registered
credential variables from command environments still apply. They do not isolate
programs or guarantee that secrets cannot be disclosed. Use a separate OS
account or environment if you need isolation.

The `web` tool uses Jecode's native HTTP support with operating-system TLS and
certificate verification. The `browser` tool controls an installed browser
through a local DevTools connection. Both can reach any destination your
machine can reach. Account sign-in uses your system browser and a callback
listener bound to `127.0.0.1`.
