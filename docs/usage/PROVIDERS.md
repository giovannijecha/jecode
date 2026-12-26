# Providers

Jecode connects to three model providers. API keys are the recommended route;
subscription sign-in remains a separate choice:

| Provider | How you connect | What you pay with |
| --- | --- | --- |
| OpenRouter | An OpenRouter API key | OpenRouter credits, at the selected model's rates. |
| OpenAI API | An OpenAI API key | OpenAI API billing, separate from a ChatGPT plan. |
| Anthropic API | An Anthropic API key | Claude API billing, separate from a Claude plan. |
| OpenAI account | Sign in with your ChatGPT account | Your ChatGPT plan's usage. |
| Anthropic account | Sign in with your Claude account (compatibility route; read [the caveat](#claude-account)) | Your account's usage settings. |

You can configure API keys and subscription accounts together, and select
their models independently. Jecode does not retry a failed API request through
subscription credentials, or a failed subscription request through an API key.
You can configure several providers and switch between them per conversation.

See [Security](../../SECURITY.md#data-sent-to-providers) for what each route
sends to providers and [Credentials](../../SECURITY.md#credentials) for local
storage and access permissions.

## Connect in the TUI

Run `jecode` in your project. On first launch, choose a provider, enter its
API key or sign in, then choose a model, effort and default [mode](MODES.md).
Use Esc to go back one step. If you leave the first step, press Enter to
restart or Ctrl+Q to quit. The last choice saves the defaults and any API
key in `~/.jecode/config.json`. Account sign-in records are saved as soon
as sign-in succeeds.

To change access later, open `/settings` → **Providers**.

## Connect from the command line

`jecode setup` runs the same configuration as a guided prompt. It lists API-key
connections before subscription accounts, connects the one you pick, checks
access without making a model request and lets you search for a model. Choose
a default mode as part of initial setup:

```text
jecode setup
```

It ends with `Saved. Model: <model>`. In a model search, type `=` followed by an
ID, such as `=provider/model-id`, to enter an exact model ID.

Running `jecode "PROMPT"` in an interactive terminal also starts setup
when the saved provider has no credentials. Piped tasks never
prompt; they fail with an instruction to run `jecode setup`.

`jecode providers` manages connections one at a time without changing the
default provider or model:

```text
jecode providers                       # each provider's route and readiness
jecode providers login openrouter      # save a key: hidden prompt or piped stdin
jecode providers login openai          # sign in to a ChatGPT account
jecode providers accounts openai       # list saved account IDs and active choice
jecode providers use openai ACCOUNT_ID # activate an existing account
jecode providers logout anthropic-api  # remove a saved key
jecode providers logout openai --account ACCOUNT_ID  # sign out of this account
```

`login` checks a key with the provider before saving it, as setup does, and
needs an existing configuration; run `jecode setup` first. For an account it
opens the same browser sign-in and makes the new account active. `logout`
removes a saved key, or signs out of the active account as Ctrl+D does on its row.
`--account ACCOUNT_ID` selects a saved account explicitly, including an inactive
one. Account listing and selection need no default configuration and make no
provider request. Selection changes the provider's active account; open Jecode
processes keep their current connections.
API-key providers bill the provider's API account; `openai` and `anthropic`
use your ChatGPT or Claude plan. A key is never accepted as an argument or
printed. To use a provider for one conversation only, pass `--provider ID`; see
[Command line](CLI.md#provider-model-effort-and-mode).

## OpenRouter API key

Create a key at <https://openrouter.ai/settings/keys>. In the TUI, choose
**Providers** → **OpenRouter** and paste the key; it shows as dots while you
type. In `jecode setup`, the key is entered hidden and checked with OpenRouter
before you choose a model. Pressing Enter on an empty key keeps the saved one.

OpenRouter selects the serving endpoint. For details and previous pins, see
[Configuration](../reference/CONFIGURATION.md#openrouter-endpoint-routing).

## OpenAI API key

Create a key at <https://platform.openai.com/api-keys>, then choose
**Providers** → **OpenAI API**. Key entry, checking, model selection and saving
follow the same steps as OpenRouter. Jecode sends requests directly to
OpenAI's Responses API; usage is billed to the API project, separately from
any ChatGPT subscription.

The API model list does not report context windows or reasoning levels.
The selector omits known model families for embeddings, images, moderation,
audio, transcription and realtime endpoints; unknown IDs remain available.
Jecode provides documented context windows, output limits and reasoning levels
for known API models, including `gpt-6.1-sol`. Other model IDs keep an unknown
window and `default` in the menu; `/effort NAME` can still request a level
explicitly. API and subscription capabilities remain separate. The API can
reject models or settings that your
project does not support; see the [OpenAI adapter reference](../development/OPENAI.md#direct-api-key).

## Anthropic API key

Create a workspace-scoped key at <https://platform.claude.com/settings/keys>,
then choose **Providers** → **Anthropic API**. Connect it through the same masked
input and model selection flow. Requests go directly to
the Claude Messages API using Jecode's identity; they do not use the Claude
Code compatibility profile. Usage is billed to the API workspace, separately
from a Claude subscription.

Keys that require an explicit workspace header are not currently configurable;
use a workspace-scoped key. Provider rejections remain visible and do not cause
a switch to subscription credentials.

## ChatGPT account

Choose **Providers** → **OpenAI** → **Add account**. Jecode opens your browser
on OpenAI's sign-in page and waits for the redirect on a local `127.0.0.1` port.
Complete the sign-in within five minutes. In `jecode setup`, press Enter while
it waits to cancel and return to the provider list. When the tokens
are saved, the browser shows a black page reading `jecode authenticated` and
`close this tab`; if the sign-in fails it reads `jecode not authenticated` and
`close this tab and try again`.

This uses OpenAI's documented
[Sign in with ChatGPT flow for open-source apps](https://developers.openai.com/siwc/token-sharing-open-source/sign-in).
Requests consume your ChatGPT plan's usage. When the plan's limit is reached,
Jecode stops and points to
[ChatGPT Settings → Usage](https://chatgpt.com/settings/usage); it never falls
back to paid API billing. Press Tab on a saved ChatGPT account to open the
same page.

The model list, context window and supported reasoning levels come from your
account's catalog. Implementation details are in
[OpenAI backend](../development/OPENAI.md).

## Claude account

Choose **Providers** → **Anthropic** → **Add account**. Jecode opens your
browser on claude.ai's authorization page and waits for the redirect on a local
port. Complete the sign-in within five minutes. The browser
ends on the same black `jecode authenticated` page once the tokens are saved, or
`jecode not authenticated` if the sign-in failed.

Read this before using it:

- This is a compatibility route, not an approved integration. Anthropic's
  [Agent SDK documentation](https://code.claude.com/docs/en/agent-sdk/overview)
  states that, unless previously approved, Anthropic does not allow third-party
  developers to offer claude.ai login or rate limits for their products. Jecode
  has no such approval.
- The authorization page names the client as Claude Code, and model requests
  present Claude Code's client identity. Jecode does not install or run Claude
  Code or read its credentials.
- Anthropic can restrict or reject this route at any time, independently of
  Jecode releases.

For supported API access, choose **Anthropic API** instead.

Requests use your account's usage settings. Jecode does not enable extra usage,
change spending limits or fall back to API billing. The full compatibility
profile and verification limits are in
[Anthropic backend](../development/ANTHROPIC.md).

Press Tab on a saved Claude account to open
<https://claude.ai/settings/usage> to view the account's limits and usage
settings. It does not change those settings from Jecode.

## Manage accounts

Open `/settings` → **Providers**. Choose **OpenAI** or **Anthropic** and
highlight a saved account:

- Enter makes that account active or starts sign-in again if it is unavailable.
  This does not switch the conversation model.
- Tab opens the provider's usage page. It may show the account already signed
  in to your browser.
- Ctrl+D signs out immediately, without confirmation. Jecode deletes that
  account's local tokens. For ChatGPT, Jecode also asks OpenAI to revoke them.
  For Claude, the remote authorization is not revoked.
  `jecode providers logout openai` signs out the active ChatGPT account;
  add `--account ACCOUNT_ID` to sign out of a different saved account.
- Tokens refresh automatically.

On an API key row in **Providers**, press Enter to add or replace the key.
A rejected replacement leaves the previous key in place. Ctrl+D removes a
configured key from `config.json` immediately, without confirmation. The
running conversation keeps its connection.

For token storage and access permissions, see
[Credentials](../../SECURITY.md#credentials); for masking, see
[Data sent to providers](../../SECURITY.md#data-sent-to-providers).

## Switch providers and models

`/model` opens the current provider's models. Press Tab to choose another
configured provider, then choose the model and effort. The change applies to
the current conversation only. Use `/settings` → **Model & effort** to set
the default for new conversations. See
[Configuration](../reference/CONFIGURATION.md#models-and-effort).

If the default provider loses its credentials, the TUI uses another configured
provider for the conversation, restores that provider's last saved model when
there is one, and shows a warning with the reason. A `--model` override is
skipped in that case, because model IDs differ between providers. Your saved
defaults do not change. New single prompts in an interactive terminal
start setup instead. With piped input, redirected stdout or `--json`, they
fail with an instruction to run `jecode setup`. Resuming a conversation uses
its saved provider unless you explicitly select another one.

## Troubleshooting

| Message or symptom | What to do |
| --- | --- |
| `No configured provider` | Connect one in `/settings` → **Providers**, or run `jecode setup`. |
| `Signed in, but ChatGPT plan access was not granted` (or `Claude plan access`) | The account signed in, but the provider did not grant plan use. Check the account's plan, then sign in again. |
| A rejected API key | Enter a valid key under **Providers** for the same provider; check its API project/workspace access and billing. |
| The ChatGPT plan's usage limit is reached | Inference stops; check [ChatGPT Settings → Usage](https://chatgpt.com/settings/usage). Jecode does not retry this error. |
| `Default provider unavailable · … · Using X for this conversation` | The default provider has no usable credentials. Reconnect it, or keep working with the fallback. |
| `Jecode is not configured. Run jecode setup in a terminal, then retry your task.` | A pipe or redirected run found no configuration. Run `jecode setup` interactively first. |
| Sign-in never completes | The attempt expires after five minutes. Start it again; make sure the browser can reach `localhost` and `127.0.0.1`. |

## Environment variables

Without a configuration file, `OPENROUTER_API_KEY` and `OPENROUTER_MODEL` can
configure a run without saving anything. Set `OPENROUTER_API_KEY` and either
`OPENROUTER_MODEL` or `--model`; when both name a model, `--model` wins for that
run. Once `config.json` exists, these variables are ignored.

```sh
OPENROUTER_API_KEY=YOUR_OPENROUTER_KEY OPENROUTER_MODEL=provider/model-id jecode "Summarize this project"
```

Replace `YOUR_OPENROUTER_KEY` and `provider/model-id` with your key and a model
ID from the OpenRouter catalog. This form is for POSIX shells; in PowerShell,
set `$env:OPENROUTER_API_KEY` and `$env:OPENROUTER_MODEL` first.
