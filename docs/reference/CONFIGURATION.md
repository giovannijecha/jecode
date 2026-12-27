# Configuration

Jecode keeps one personal configuration for your user account. There is no
project-level configuration file; project rules belong in
[`AGENTS.md`](../usage/PROJECT_INSTRUCTIONS.md). Connecting providers is covered in
[Providers](../usage/PROVIDERS.md). See [Files Jecode keeps](FILES.md) for the
local layout and [Security](../../SECURITY.md#credentials) for credential storage.

## Change settings

Most settings have two scopes:

- **This conversation.** After setup, `/model`, `/effort` and `/mode`
  change the current conversation. The choice is saved with it and restored on
  resume, but new conversations do not inherit it. The run options `--provider`,
  `--model`, `--effort` and `--mode` choose the same things when a
  conversation starts or resumes; see
  [Command line](../usage/CLI.md#provider-model-effort-and-mode).
- **Defaults.** `/settings` and `jecode settings` save defaults for new
  conversations, launches, single prompts and pipes. Saving a default does not
  change the current conversation, except where noted below.

| `/settings` item | What it sets |
| --- | --- |
| **Model & effort** | Enter chooses the default model, then effort. Tab on this row changes only the default effort. |
| **Default mode** | The [mode](../usage/MODES.md) for new conversations: Inspect or Full. |
| **Context** | **Auto-compact at** and **Cache retention**; both apply immediately, including to the current conversation. |
| **Theme** | Which inks the interface uses: **Auto**, **Dark** or **Light**. Applies at once, to the current conversation and to new ones; see [Theme](#theme). |
| **Providers** | API keys and account sign-in; see [Providers](../usage/PROVIDERS.md). |

If no model is configured yet, choosing the first one in the TUI (even via
`/model ID`) also asks for a default mode. Confirming saves the model, effort
and mode as defaults.

### From the command line

`jecode settings` shows every saved default and `jecode settings path` the
file and the Jecode home. `jecode settings get KEY` prints one value and
`jecode settings set KEY VALUE` changes it through the same validation and
save as `/settings`:

| Key | Values | `/settings` item |
| --- | --- | --- |
| `model` | A model ID; add `--provider ID` to change provider too. The provider needs a saved key or active account. A different model resets the default effort to `default`. | **Model & effort** |
| `effort` | `default`, `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, `ultra`; checked against the model's catalog on OpenRouter and Anthropic. | **Model & effort** → Tab |
| `mode` | `inspect` or `full`. | **Default mode** |
| `auto-compact` | A whole percentage from 1 to 99, with or without `%`. | **Context** → **Auto-compact at** |
| `prompt-cache` | `5m` or `1h`. | **Context** → **Cache retention** |
| `theme` | `auto`, `dark`, `light`. | **Theme** |

`provider` is shown with the model and is read only. Changing a value needs an
existing configuration: run `jecode setup` first. API keys and accounts are
managed with `jecode providers`. Output never includes a credential.

To inspect the default, run `jecode settings get mode`. To change it for new
conversations, run `jecode settings set mode inspect` or `jecode settings set mode full`.
Resume restores the saved conversation mode, not this default. If that mode is
missing, resume uses Inspect unless you explicitly pass `--mode full`.

## Models and effort

| Action | Effect |
| --- | --- |
| `/model` | Choose a model and effort. The TUI starts on the current provider; press Tab in the model list to choose another. |
| `/model ID` | Switch this conversation to model `ID` on the current provider. The TUI opens the effort selector when the catalog lists `ID`. If the ID is unlisted or the catalog fails to load, Jecode uses `default` effort. |
| `/effort` or `/effort NAME` | Change this conversation's reasoning effort. |
| `jecode --model ID "task"` | Use model `ID` for this conversation without changing defaults. A different model starts at `default` effort unless `--effort` names one. |
| `jecode settings set model ID` | Save model `ID` as the default; see [From the command line](#from-the-command-line). |

The effort selector uses the model's catalog or documented API capabilities.
For known OpenAI API models, Jecode supplies the levels documented by OpenAI
because its API catalog omits them. Unknown model IDs retain `default`, which
leaves the choice to the provider. On the OpenAI API and ChatGPT routes,
`/effort NAME` can request a level the selector does not list; the provider may
reject it. On OpenRouter and Anthropic, Jecode refuses a level the model's catalog
does not list, or a model the catalog does not contain.

Switching model or provider keeps the conversation, its history, attachments,
processes and browser. Provider-specific data, such as encrypted reasoning, is
sent only back to the backend, account and model that produced it; another
model receives the portable history.

## Automatic compaction

Requests grow with the conversation. Until a request would exceed a share of the
model's usable input budget, set by **Auto-compact at** (default 80%), Jecode only
appends to it, so earlier messages can come from the provider's prompt cache.
At that point the model summarizes earlier work and keeps the recent messages
verbatim. The original history stays saved and readable. See
[Long-running work](../usage/LONG_WORK.md#context-and-compaction) for what is kept.

Set the threshold in `/settings` → **Context** → **Auto-compact at** as a whole
number from 1 to 99, with or without `%`. A saved change applies from the next model request,
including in the current conversation and its collaborators. A higher value
uses more of the budget before compacting. The provider determines the window;
there is no separate window setting. See [OpenAI context limits](../usage/LONG_WORK.md#openai-context-limits).

If even the instructions, your original requests and a minimal summary cannot
fit, the turn stops with an error that names the budget. Raise the threshold or
choose a model with a larger context window, then continue.

## Prompt cache

`/settings` → **Context** → **Cache retention** chooses **5 minutes**, the default,
or **1 hour** for the unchanged start of Claude requests. The choice applies
from the next request, in the current conversation and its collaborators, for
Claude on Anthropic, the Claude plan and OpenRouter. Jecode always requests
one-hour retention for its own shared instructions and tools on Anthropic and
the Claude plan. Other models keep their provider's automatic caching.

These settings request a cache lifetime; the provider determines whether a
prefix is cached or reused.

## Theme

Unstyled cells keep the terminal background. `/settings` → **Theme**
chooses the inks the text and surfaces use:

| Choice | Inks |
| --- | --- |
| **Auto** | Uses the Light palette on a terminal that reports a light background and Dark otherwise, including when the terminal does not answer. This is the default. |
| **Dark** | Inks for a dark terminal, whatever the terminal says. |
| **Light** | Inks for a light terminal, whatever the terminal says. |

A choice that does not match the terminal reads badly, because no background is
drawn to make up for it. The change applies at once, to the current conversation
and to new ones. See [TUI theme](../development/TUI_THEME.md) for how the terminal is
queried.

## OpenRouter endpoint routing

Choose OpenRouter, a model and a reasoning effort. OpenRouter chooses the
serving endpoint and handles fallbacks according to your account settings.
Jecode sends a conversation ID for cache affinity, not an endpoint preference.
When OpenRouter reports the serving provider or a charge, the TUI includes
those facts in the turn status. Single prompts without `--json`
write them to standard error. This includes billed responses even if the turn fails.

**Previous endpoint pins no longer apply**, even when you resume a conversation.
If you need to restrict which providers can receive your requests, check your
OpenRouter account settings before using the model. Jecode ignores old
`backends.openrouter.routing` entries and preserves them as unknown fields
when saving other settings.

## The configuration file

Settings live in `~/.jecode/config.json` (`%USERPROFILE%\.jecode\config.json` on
Windows). Jecode writes it from setup and `/settings`; you can also edit it.
Files containing the retired root-level `openrouter` block are unsupported and
left unchanged. Keep provider settings under `backends` and remove the retired
block manually before launching; Jecode does not migrate it.
A typical file after connecting OpenRouter and then choosing a ChatGPT model as
the default:

```json
{
  "selection": {
    "backend": "openai",
    "model": "chatgpt-model-id",
    "effort": "default"
  },
  "backends": {
    "openai": { "model": "chatgpt-model-id" },
    "openrouter": {
      "api_key": "YOUR_OPENROUTER_KEY",
      "model": "provider/model-id"
    }
  },
  "context": { "auto_compact_percent": 80, "prompt_cache": "5m" },
  "appearance": { "theme": "auto" },
  "mode": "inspect"
}
```

| Field | Meaning |
| --- | --- |
| `selection` | The default `backend`, `model` and `effort` for new conversations. API-key IDs are `openrouter`, `openai-api` and `anthropic-api`; subscription IDs remain `openai` and `anthropic`. |
| `backends.<id>.model` | The last saved model for each provider, used when Jecode falls back to that provider. |
| `backends.<id>.api_key` | The API key for `openrouter`, `openai-api` or `anthropic-api`. See [credential storage](../../SECURITY.md#credentials). |
| `context.auto_compact_percent` | Compaction threshold, 1–99. Default 80. |
| `context.prompt_cache` | How long Claude prompt caches last: `5m` or `1h`. Default `5m`. |
| `appearance.theme` | `auto`, `dark` or `light`. Default `auto`. |
| `mode` | Top-level string: `inspect` or `full`. If absent, including in an older configuration, the default is `inspect`. |

Rules for the file:

- It must be a JSON object of at most 64 KiB.
- Unknown fields are kept when Jecode saves.
- If the file is invalid or unreadable, setup and launch stop with an error and
  leave the file unchanged so you can fix it.
- Saves replace the file atomically. On Unix a new file gets mode `0600` and a
  new directory `0700`; on Windows the file inherits your profile's permissions.
- Jecode never reads `.env` files.

## Environment variables

| Variable | Effect |
| --- | --- |
| `JECODE_HOME` | Absolute path of the [Jecode home](FILES.md#jecode-home); relative paths are rejected. |
| `JECODE_BROWSER` | Path to the browser executable for the `browser` tool. A conversation that starts without a usable browser omits the tool until a new conversation. |
| `OPENROUTER_API_KEY`, `OPENROUTER_MODEL` | Configure a run when no `config.json` exists; see [Providers](../usage/PROVIDERS.md#environment-variables). |
| `JECODE_UPDATE_REGISTRY` | An npm registry mirror for `jecode update`, instead of `https://registry.npmjs.org`. |

## Network proxies

Set `HTTPS_PROXY` for HTTPS and `HTTP_PROXY` for HTTP on Windows or Linux.
Lowercase names also work. Use an HTTP proxy without credentials, as
`http://host:port` or `host:port`. Other schemes fail rather than bypass the proxy.
Without a proxy for the requested scheme, Windows uses the system proxy
configuration (WinHTTP automatic proxy) and Linux connects directly.

Loopback addresses always connect directly. `NO_PROXY` bypasses both environment
and system proxies for a comma-separated list of hosts or domains. `example.com`,
`.example.com` and `*.example.com` cover the domain and its subdomains. Use `*`
to bypass all proxies.

OpenAI conversations first try a WebSocket to the same host, using the same proxy
route. If the connection is refused, does not open within 15 seconds or keeps
closing, the request goes over HTTP and that conversation stays on HTTP for 5 minutes.
If the WebSocket receives nothing for 2 minutes during a request, the retry
uses HTTP on the same provider route and the conversation stays on HTTP for
5 minutes.
