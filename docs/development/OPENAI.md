# OpenAI backend

The OpenAI adapter sends Responses requests with a direct API key (`openai-api`)
or a ChatGPT account through Sign in with ChatGPT (`openai`). Authentication,
wire format, provider state and
caching belong to the adapter in `auth/openai/` and `backend/openai/`; tools,
canonical history and terminal rendering are shared with the other backends.

User setup is described in [Providers](../usage/PROVIDERS.md#chatgpt-account).

## Direct API key

`openai-api` uses the [OpenAI API](https://developers.openai.com/api/reference/overview)
with a Bearer API key and the ordinary `data` model catalog. It shares Responses
translation, streaming and tool execution with the account adapter, but sends
no ChatGPT `session-id` header. Responses use `store: false`; Jecode keeps its
own recoverable conversation.

The API-key route honors an explicit internal output-token allowance with
`max_output_tokens`; the subscription route continues to omit that field. For
models with documented limits the allowance is the maximum output, reduced so
the estimated input plus output fits the context window. Other models send no
allowance.

The catalog's order is unspecified, so the selector lists models newest first by
their `created` time. It omits established embedding, image, moderation, audio,
transcription and realtime model families that use other endpoints, as listed in
the [OpenAI model reference](https://developers.openai.com/api/docs/models).
Unrecognized IDs remain available, and `/model ID` still accepts explicit IDs.
Catalog entries do not supply context or effort metadata. `metadata.rs` supplies
documented API context windows, input and output limits, and reasoning levels
for these exact model IDs (limits checked 2026-12-01):

| API model | Context window | Maximum input | Maximum output | Explicit reasoning levels, in addition to `default` |
| --- | ---: | ---: | ---: | --- |
| [`gpt-6.2-sol`](https://developers.openai.com/api/docs/models/gpt-6.2-sol), [`gpt-6.2-astra`](https://developers.openai.com/api/docs/models/gpt-6.2-astra), [`gpt-6.1-sol`](https://developers.openai.com/api/docs/models/gpt-6.1-sol), [`gpt-6-astra`](https://developers.openai.com/api/docs/models/gpt-6-astra) | 1,050,000 | 922,000 | 128,000 | `low`, `medium`, `high`, `xhigh`, `max` |
| [`gpt-6-sol`](https://developers.openai.com/api/docs/models/gpt-6-sol), [`gpt-6-luna`](https://developers.openai.com/api/docs/models/gpt-6-luna), [`gpt-6.1-terra`](https://developers.openai.com/api/docs/models/gpt-6.1-terra) | 1,050,000 | 922,000 | 128,000 | `none`, `low`, `medium`, `high`, `xhigh`, `max` |

Jecode computes its initial auto-compaction threshold from the maximum input.
Subscription windows come from account metadata and may differ. Other IDs keep
an unknown window and `default` in the selector, and explicit `/effort NAME`
remains available without local capability rejection. Automatic title and
compaction requests use an explicit effort when supported by known metadata.
Unknown models keep the provider default.

Keys have separate hashed identities for provider-owned history
and usage. Key errors never retry with an account, and the existing account
backend ID keeps saved subscription conversations on their original route.
For key storage and access permissions, see [Credentials](../../SECURITY.md#credentials).

## Sign in with ChatGPT

Jecode follows OpenAI's documented
[sign-in flow for open-source apps](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)
as a native public client with its own identity, without a client secret or
partner API key. It never reads Codex credentials, reuses a Codex client ID or
depends on the Codex CLI.

1. Jecode keeps a stable `ext_agent_host_id` for the installation. The first
   registration sends `client_id=dynamic_agent_client` and
   `agent_name_hint=Jecode`, and receives an issued client ID that is used for
   the code exchange and kept with the account.
2. A loopback listener starts on `127.0.0.1` with a random port before the
   system browser opens. The redirect URI is
   `http://127.0.0.1:<port>/auth/callback`. Each attempt has fresh state, an
   OIDC nonce and a PKCE S256 verifier, and expires after five minutes.
   Unrelated or invalid callbacks receive HTTP 400, 404 or 405 without ending the
   attempt; a matching provider error ends it.
   The browser of a valid callback waits until the tokens are saved; declined and
   invalid callbacks are answered at once. Either way it gets a black page reading
   `jecode authenticated` and `close this tab`, or `jecode not authenticated` and
   `close this tab and try again`. The page comes from `auth/landing.rs` and
   `auth/landing.html`, shared with the other loopback sign-ins.
3. Jecode verifies the ID token's signature against OpenAI's JWKS, along with
   the issuer, the issued-client audience, expiry and nonce. The verified
   subject becomes the account identity, and signing in again must match the
   selected account.
4. Jecode requests the documented identity and plan-use scopes for the resource
   `https://api.openai.com/v1`, and requires the granted
   `chatgpt.tokens.use.direct` scope before inference.

Credential storage and access permissions are described in
[Security](../../SECURITY.md#credentials). The host identity and each verified
registration survive sign-out. Refresh rereads the
record under an OS file lock and replaces the rotating token set atomically. An
omitted or null `refresh_token` in a refresh response keeps the previous one, as
[RFC 6749 section 6](https://www.rfc-editor.org/rfc/rfc6749#section-6) allows.
The access token stays in memory until it nears expiry or the record file
changes.

Sign-out removes local credentials under the account lock, even after
cancellation, then releases the lock and attempts remote revocation. At startup,
malformed records are skipped and counted; filesystem errors and a corrupt
selected account remain explicit errors. The account picker keeps
registrations apart even when they share an email address.

During `jecode setup`, a scoped console reader lets Enter cancel a pending
sign-in. It is stopped and reaped before setup reads the next prompt.

## Cryptography and transport

Random bytes, SHA-256 and RSA signature checks use Windows .NET cryptography,
macOS Security and CommonCrypto, or the system Linux libcrypto. HTTPS uses
Windows WinHTTP, macOS CFNetwork, or Linux sockets with the system libssl and
its certificate and hostname verification. The WebSocket uses WinHTTP on Windows,
`NSURLSessionWebSocketTask` on macOS, and on Linux an owned RFC 6455 client over
the same TLS channel, which checks the upgrade's accept value with libcrypto's
SHA-1. The adapters are compiled at build time and embedded in the executable.
Request bodies and bearer tokens reach them on stdin, never in arguments or files.
No external crate or copied cryptographic code is used.

## Responses route

For ChatGPT accounts, OpenAI's
[preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)
define this route; it is narrower than the API-key Responses API.

- **Catalog.** `GET https://api.openai.com/v1/models` with the account token.
  Jecode keeps models with `visibility: "list"` in server order. It starts with
  the model's valid `max_context_window`, or its standard `context_window` when
  the maximum is unavailable. A context rejection for a request estimated
  above the standard window lowers the conversation budget to that window and
  triggers compaction. Capacity stays unknown if neither value is valid. The
  catalog also supplies `supported_reasoning_levels` and
  `default_reasoning_level`. Missing effort metadata keeps the provider
  default, and `/effort NAME` can request a level explicitly.
- **Generation.** `POST https://api.openai.com/v1/responses` with
  `stream: true`, `store: false` and the full required history in `input`. No
  continuation IDs, server conversations, output-token caps or unsupported
  sampling parameters are sent.
- **WebSocket.** Conversations send the same request as a
  `response.create` event over one WebSocket on the same path, on both the
  ChatGPT and API-key routes. The full history is sent and
  `previous_response_id` is not used, so nothing depends on connection state.
  Dated transport comparisons are in the
  [performance report](../reports/PERFORMANCE_RESULTS.md#provider-transports).
  A refused upgrade or a
  connection that closes twice before answering sends the request over HTTP and
  keeps that conversation on HTTP for 5 minutes. A connection that closes during
  a response is an ordinary temporary failure. Connections are replaced after 55
  minutes, ahead of the provider's 60-minute limit, and close after 5 idle minutes,
  because a finished collaborator keeps its backend. Each request asks for the
  access token as HTTP does: a refreshed token replaces the connection and a
  sign-out closes it, since the upgrade authenticates only once. Changing the
  conversation closes its socket so the upgrade's `session-id` follows the new
  conversation. Requests without a conversation, such as titles, stay on HTTP.
- **Tools.** System instructions become `instructions`; local calls and results
  become function-call items, with function definitions grouped in a namespace.
- **Native state.** Ordered output items, encrypted reasoning and assistant
  phases are preserved and replayed only to the same account and model.
  `response.output_item.done` items are kept even when the final response's
  `output` array is empty.
- **Completion.** Calls are returned only after `response.completed`. Failed,
  incomplete and interrupted streams stay distinct.
- **Usage limits.** The error code
  `subscription_sharing_usage_limit_exceeded` stops inference and points to
  `https://chatgpt.com/settings/usage`. Other HTTP 429 responses, `slow_down`
  and `server_is_overloaded` are retried, honoring `Retry-After` in seconds or
  as an HTTP date.
- **Prices.** Account prices stay unknown; Jecode never reports an invented zero
  charge.

## Caching

The local transcript is the recoverable copy and is independent of provider
caching. A request with a conversation sends its key as `prompt_cache_key`; the
ChatGPT route also sends it as the `session-id` header for cache affinity.
Collaborators use the main conversation's key, and requests without a conversation
send neither. A stable key does not guarantee a cache hit. The subscription route rejected explicit `prompt_cache_options`, so Jecode
relies on implicit caching and sends runtime session state as developer
messages anchored where each was first sent, added again only when it changes,
so earlier requests stay an identical prefix. Reported `cached_tokens` appear with
the completion.

The stream reports progress as soon as a reasoning or tool-call item opens, so
the TUI leaves "Waiting for model" when work starts. Separate assistant message
items are joined with a blank line in both the display and the saved text.

## Verification

Offline fixtures use isolated account records and loopback HTTP. They never read
Codex credentials or start a real sign-in, and a passing run does not establish
account eligibility or real plan inference. The opt-in live checks use the
selected saved ChatGPT account and consume plan usage; see
[Development and testing](TESTING.md#live-provider-checks).
