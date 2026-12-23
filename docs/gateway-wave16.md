# Gateway wave 16 — connectable provider/protocol surfaces

Local v0.1 only; nothing published. All new surfaces are native Rust
in `crates/gateway` (`providers.rs`, `responses.rs`, wiring in
`lib.rs`, Gemini embeddings in `embeddings.rs`) and run through the
existing routing / failover / credential-pool / circuit-breaker /
hedging / guardrail / cache / virtual-key / accounting path — no
parallel request path was added.

## New upstream provider kinds

Set `kind` in the provider row of `unified.json`:

| kind | wire surface | auth |
|---|---|---|
| `ollama` | `POST {base}/api/chat`, NDJSON streaming | none needed; configured key sent as Bearer (Ollama Cloud / proxies) |
| `gemini` (alias `google`) | `POST {base}/v1beta/models/{model}:generateContent`, `:streamGenerateContent?alt=sse` streaming | `x-goog-api-key` header, never a URL query key |
| `azure` / `azure-openai` | `POST {base}/openai/deployments/{model}/chat/completions?api-version=2024-10-21` (model = deployment name; `UNIFIED_AZURE_API_VERSION` overrides; a base ending `/openai/v1` uses Azure's v1 surface) | `api-key` header |
| `openai`, `anthropic` | unchanged wire shapes | Bearer / `x-api-key` |

Kind strings are case/whitespace tolerant with the usual aliases
(`openai-compatible`, `google-gemini`, `azure_openai`, …).

Translation coverage: system prompt, multi-turn history, tool
definitions + forced/allowed tool choice (Gemini `toolConfig`
ANY/AUTO/NONE + `allowedFunctionNames`; Ollama has no tool-choice
control, so a forced choice fails closed and fails over instead of
silently becoming auto), tool-call history and results (Gemini
`functionCall`/`functionResponse` with role merging), images
(base64 inline for both; file URI for Gemini; image URLs are never
fetched for Ollama), documents (text/inline/URI where the provider
can carry them), temperature/top_p/top_k/seed/stop, max tokens,
thinking/reasoning effort, structured output (`response_format`
json_object/json_schema → Gemini `responseMimeType`/`responseSchema`
with rejected schema keys stripped and `type:["string","null"]`
becoming `nullable`; Ollama `format`), sampling penalties (Gemini),
usage including Gemini cached/thought tokens and Ollama eval counts,
safety blocks as refusals, and structured upstream errors
(Gemini `{error:{code,message,status}}`, Ollama `{error:"…"}`).

Features with no twin fail closed with a structured
invalid-request error so failover can still serve the request from
another provider: `logit_bias`, non-zero penalties on Ollama,
forced tool choice on Ollama, `parallel_tool_calls:false` on
Ollama/Gemini, more than 5 stop sequences on Gemini, document/file
references neither can carry. Caller `metadata`/`user` are dropped
(observability data, same as the Anthropic render).

Streaming: Ollama NDJSON and Gemini SSE are translated chunk by
chunk into OpenAI chunks (`providers::TranslatedStreamReader`) and
carried by the existing pump to either client dialect, so monitor
lifecycle, backpressure, client-disconnect cancellation, partial
usage and the wave-15 commit-point hedging apply unchanged
(hedging across kinds is tested). Exactly-once invariants: one
role chunk, tool calls once with stable indices and complete
arguments, one finish, one usage chunk when reported, one
`[DONE]`/`message_stop`; content after the terminal marker is
ignored (a trailing Gemini usage chunk still counts); malformed,
oversized, error-object or truncated streams produce one terminal
error event, never a fabricated clean finish; an error object as
the first chunk is a pre-commit failure and fails over. Tool
requests are still never hedged.

Credential pools rotate on the new kinds exactly like
OpenAI/Anthropic (`BASE`, `BASE_2`, … auto-discovery included);
monitor events contain labels/codes only, never key material
(asserted in tests).

## Root bugs fixed

- **Base-URL doubling (all kinds).** Operators paste the
  vendor-documented base, which already carries the version
  segment (`https://api.openai.com/v1`,
  `http://localhost:11434/api`,
  `https://generativelanguage.googleapis.com/v1beta`). The gateway
  appended `/v1/chat/completions` unconditionally, producing
  `/v1/v1/chat/completions` and a dead provider. Endpoint
  construction (`providers::chat_endpoint` /
  `embeddings_endpoint`) now appends only what is missing,
  including a base that already ends in the full operation path,
  and preserves an operator query string.
- **Empty auth headers.** A keyless provider sent
  `Authorization: Bearer ` / empty `x-api-key`, which keyless local
  OpenAI-compatible servers (and some proxies) reject. An empty key
  now sends no auth header.
- **Dedicated embedding upstream kind was hardcoded `openai`**, so
  an Ollama/Gemini dedicated embedding upstream would have received
  an OpenAI-shaped call with the wrong auth. It now matches its
  registered embedding kind, and embedding endpoint/auth
  construction is kind-aware (Azure deployment embeddings, Ollama
  `/api/embed` base tolerance, Gemini `batchEmbedContents`).

## New ingress surfaces

- `POST /v1/responses` — OpenAI Responses API, translated onto the
  chat ingress (routing/failover/hedging guards/virtual
  keys/guardrails/cache/accounting unchanged) and rendered back as
  a Responses object or the Responses SSE event sequence
  (`response.created` … `response.completed`, strictly increasing
  `sequence_number`, exactly one terminal). String/item input,
  `instructions`, function tools, tool choice, reasoning effort,
  `text.format`, multimodal parts and function-call round-trips
  are supported. `previous_response_id`/`conversation` (stateless
  gateway), hosted tools (`web_search`, `file_search`, …),
  `background:true` and unknown item types fail closed with 400.
- `POST /v1/messages/count_tokens` — Anthropic SDK surface; local
  estimate (framing + text + tool definitions + flat per-image
  allowance), no upstream call, no usage/budget charge, same
  auth/model-visibility rules as the models list.
- `GET /v1/models/{id}` — OpenAI SDK `models.retrieve`; invisible
  or unknown models are 404 (percent-encoded ids decoded).
- Trailing-slash tolerance and no-`/v1` aliases (`/models`,
  `/chat/completions`, `/messages`, `/embeddings`, `/responses`)
  for clients whose base URL already carries or omits `/v1`.

## Proof

`crates/gateway/tests/wave16_providers.rs` — live fault injection
against scripted local mock upstreams: Ollama buffered tool call +
usage + `/api` base tolerance + no empty auth; Ollama NDJSON
streaming to an Anthropic client (split writes, exactly-once
terminal/tool, post-terminal bytes ignored); malformed and
truncated NDJSON terminal errors; forced tool choice failing
closed and failing over with zero Ollama hits; Gemini buffered
function call, schema sanitisation, key-in-header-not-URL; Gemini
streaming exactly-once with trailing content ignored; safety
block as refusal; Gemini 429 failover to Ollama with a
secret-free monitor; Gemini credential-pool rotation on 401;
Azure deployment path/`api-key`/`api-version`; OpenAI/Anthropic
base non-doubling; hedged streaming slow-Ollama vs fast-Gemini
(one stream, winner only); Gemini + Azure embeddings; Responses
tool round-trip, streaming sequence, fail-closed surfaces; model
retrieve / count_tokens / aliases. Unit tests in `providers.rs` /
`responses.rs` cover the endpoint matrix, fail-closed renders,
role merging, byte-at-a-time stream translation and terminal
marker requirements.

## Honest caps

- No real Ollama/Gemini/Azure endpoint was called; proof is local
  mock upstreams implementing the documented wire shapes. HTTPS/h2
  to these providers rides the existing transport.
- Responses streaming events are rendered from the completed
  outcome (buffered SSE, the existing `Gateway::handle` contract),
  not token-incremental; chat `handle_streaming` remains the
  incremental path. Responses are not stored (`store:false` in the
  reply), so there is no `GET /v1/responses/{id}`.
- Gemini thought signatures are not replayed (unsigned reasoning
  history is dropped, as on other cross-provider paths); generated
  media parts from Gemini are not fabricated into chat text.
- `count_tokens` is an estimate, labelled as such; it is not the
  provider's tokenizer.
- A Gemini base pointing at Google's OpenAI-compatibility surface
  (`…/v1beta/openai`) should be registered as kind `openai`, not
  `gemini`.
