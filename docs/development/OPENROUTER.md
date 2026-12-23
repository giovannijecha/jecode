# OpenRouter backend

The `openrouter` adapter uses an API key and OpenRouter's chat-completions
route at `https://openrouter.ai/api/v1`. `backend/openrouter/` owns the model
catalog, request translation, streaming and reported usage. The agent loop,
tools and saved conversation are shared with the other backends. For key setup,
see [Providers](../usage/PROVIDERS.md#openrouter-api-key).
For key storage and access permissions, see [Credentials](../../SECURITY.md#credentials).

## Catalog and capacity

`GET /models?supported_parameters=tools` supplies the selector catalog. Search
adds a percent-encoded `q` and `limit=10`. Jecode keeps distinct, valid IDs whose
entry declares `tools`; it reads display names, prompt and completion prices,
and declared reasoning efforts. A `null` effort list offers every level except
`none` when reasoning is mandatory.
Prices in the catalog are converted to USD per million tokens. The selected
model's capacity comes from the same search with its ID: the exactly matching
entry supplies its context length, optional top-provider output limit and input
modalities. Without a match among those results, context stays unknown;
metadata for the selected model is cached on its backend instance.

## Request and routing

Each generation sends `POST /chat/completions` with `stream: true`, the selected
model, projected message history and function tool definitions when requested.
An explicit output allowance becomes `max_completion_tokens`; a non-default
effort becomes `reasoning.effort`. The adapter sends the API key as a Bearer
header, and this route adds `X-OpenRouter-Metadata: enabled`. Canonical tool calls
are translated to function-call messages; compatible native reasoning and
function-call data can be replayed to the same backend, account and model.

Attachments are materialized at the adapter boundary: images become
`image_url` parts and PDFs become `file` parts. Requests carrying files select
the `file-parser` plugin's `native` engine when the model declares file input,
or `cloudflare-ai` otherwise.

OpenRouter selects endpoints and handles fallbacks. Jecode does not fetch an
endpoint listing, rank providers or send a `provider` override. Requests for a
saved conversation carry its `session_id` for cache affinity, including summary
requests. Collaborators use the parent conversation's ID. This is a cache hint,
not a guarantee that successive responses come from the same provider.

## Streaming and cache

The stream decoder handles fragmented SSE, emits text, reasoning, tool-work
and usage updates, and assembles function arguments by index. It returns
executable calls only after `[DONE]`, contiguous call indexes and a complete
`stop` or `tool_calls` finish reason. A JSON completion on a non-SSE response
uses the same final validation. Reported serving provider, token counts,
cached and written tokens, and charge are retained when supplied; missing
cost is not treated as free.

Shared request projection anchors changed instructions and runtime state at
their first send, adding later changes instead of rewriting accepted history.
It adds a continuation note when a new request would otherwise end with an
assistant answer. OpenRouter removes internal state markers before sending
the request. For agent requests to Claude model IDs, it marks up to four recent
durable text boundaries with `cache_control`; the chosen prompt-cache lifetime
adds `ttl: "1h"` for the one-hour option. Known OpenAI GPT-5.6 and GPT-6 IDs
receive the plain ephemeral markers. The markers and stable `session_id` seek
cache reuse; the adapter reports a hit only from provider usage fields.

## Failures and verification

HTTP status and provider error codes distinguish context, temporary, rate-limit,
rejected-key and terminal failures. Retry-After is retained for the shared
retry path. Diagnostics redact the configured key before truncation. A
truncated stream, malformed tool calls or an incomplete finish cannot execute
calls from that response. The route does not switch credentials on an error.

After setting up the platform toolchain (on Windows, follow
[Windows toolchain](TESTING.md#windows-toolchain)), run the focused offline
fixtures from the repository root:

```text
cargo test --locked --offline --bin jecode -- backend::openrouter:: agent::affinity_tests::
```

These tests exercise catalog parsing, session affinity, cache markers,
native HTTP, SSE assembly, tool validation, usage and error handling with
loopback responses and synthetic credentials. A passing fixture run does not
verify current OpenRouter service behavior, a particular model, or live
inference. Live provider checks are opt-in; see
[Development and testing](TESTING.md#live-provider-checks).
