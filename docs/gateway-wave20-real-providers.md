# Gateway wave 20 lane C — real-provider paths without a key

Date: 2026-12-24. Method: one minimal request per public endpoint
with **no credential at all** (no key, no cookie, no account),
capturing status + error shape; then the same shapes replayed
against local mocks in `crates/gateway/tests/wave20_real_providers.rs`.
No real key was used anywhere in this lane.

## Honest proof label

- **Proven**: live unauthenticated error shapes below; semantic
  classification + failover of those shapes (L1 mock, real sockets);
  corrected preset endpoint paths (live 404/200-OK evidence).
- **Unproven (L2, Ali-manual)**: every real-key success path —
  OpenAI, OpenAI Responses, Anthropic, Gemini, Azure OpenAI (needs
  a real resource name; the placeholder host does not resolve),
  Ollama Cloud, Bedrock (real AWS account), Vertex (real GCP
  project), OpenCode Console/Go (Ali's subscription), and every
  OpenAI-compatible preset with a real key. Nothing here claims L2.

## Live no-key results (native kinds)

| Provider | Endpoint probed | Status | Real shape | Gateway classification |
|---|---|---|---|---|
| OpenAI chat | `api.openai.com/v1/chat/completions` | 401 | `error{message,type:invalid_request_error,code:null}` | 502 `upstream_auth`, rotate |
| OpenAI Responses | `api.openai.com/v1/responses` | 401 | same nest, "Missing bearer…" | 502 `upstream_auth`, rotate |
| Anthropic | `api.anthropic.com/v1/messages` | 401 | `{type:error,error{type:authentication_error}}` | 502 `upstream_auth`, rotate |
| Gemini | `generativelanguage.googleapis.com/v1beta/models/…:generateContent` + `/v1beta/models` | 403 | `error{code:403,status:PERMISSION_DENIED,details[].reason:ACCESS_DENIED}` | 502 `upstream_auth`, rotate |
| Vertex (placeholder project) | `us-central1-aiplatform.googleapis.com/v1/projects/YOUR-PROJECT/…:generateContent` | 401 | `error{status:UNAUTHENTICATED,details[].reason:CREDENTIALS_MISSING}` | 502 `upstream_auth`, rotate |
| Ollama Cloud | `ollama.com/api/chat` | 401 | `{"error":"Unauthorized"}` (string) | 502 `upstream_auth`, rotate |
| Ollama Cloud tags | `ollama.com/api/tags` | 200 | public `models[]` list | discovery `ok` |
| Bedrock | `bedrock-runtime.us-east-1.amazonaws.com/model/…/converse` | 403 | `{"Message":"Authorization header is missing"}` + `x-amzn-errortype: AccessDeniedException:…` | 502 `upstream_auth`, rotate (header now read) |
| Azure OpenAI | `YOUR-RESOURCE.openai.azure.com/…` | transport | placeholder host closes connection; no real resource exists to probe | **unproven**, documented Azure shapes mocked |
| OpenCode Console | `opencode.ai/inference/openai/v1/chat/completions` | 400 | `error{type:server_error,"Model is unavailable"}` | 502 `upstream_server_error`, next provider (was: 400 to caller) |
| OpenCode Console models | `…/inference/openai/v1/models` | 200 | public `data[]` list | discovery `ok` |
| OpenCode Go | `opencode.ai/inference/go/openai/v1/chat/completions` | 400 | `{type:error,error{type:MissingSessionID}}` (gateway derives the session header in the real path) | 400 invalid, clean message |

## Live no-key results (OpenAI-compatible presets, sample)

401 `upstream_auth` with clean message for: OpenRouter (numeric
`code:401`), DeepSeek, Groq (`invalid_api_key`), Mistral
(`{"detail":…}` — was a raw JSON blob), xAI
(`{"code":"unauthenticated:no-credentials","error":"…"}`), Together
(`missing_api_key`), Perplexity (numeric code), Cohere compat,
Moonshot, DashScope intl/us, Baseten (string error), DeepInfra
(documented path), Jina embeddings (`detail` + `AUTH_MISSING_API_KEY`),
Replicate (RFC-9457 problem JSON). 403: Novita top-level
`{code:403,reason:INVALID_API_KEY,message}`. 400 auth: AI21
`{"detail":"Bad request: bad or missing authentication."}` (was:
400 to caller, no failover). Model-first 404 `model_not_found`:
Fireworks (`code:NOT_FOUND`), SambaNova, NVIDIA NIM (plain text).
HTML 401: Hugging Face router (was: markup flood to client; now
`upstream 401: non-JSON error body`). Top-level shape: Cerebras
`{message,type,param,code:wrong_api_key}` (was: blob).

Transport timeouts in this environment (no verdict on the
provider, retry is Ali-manual/CI): SiliconFlow (+CN), MiniMax,
Hyperbolic, Nebius, Friendli, Featherless, Scaleway, OVHcloud,
Voyage embeddings; Lambda closed the connection. Anthropic,
Fireworks, Cerebras and DashScope timed out once and answered on
retry — egress here is slow, not a provider signal.

## Bugs found live and fixed in `crates/gateway`

1. **Wrong preset paths.** Perplexity base `api.perplexity.ai`
   built `/v1/chat/completions` → live 404 empty; real path is
   `/chat/completions`. GitHub Models base `…/inference` built
   `/inference/v1/chat/completions` → live `200 OK` text/plain
   health page (a silent false success); real path is
   `/inference/chat/completions`. DeepInfra `/v1/openai` built
   `/v1/openai/v1/chat/completions` → live 404 `{"detail":"Not Found"}`;
   versioned `/openai` roots (DeepInfra, Novita) now append only
   `/chat/completions`. Databricks preset likewise carries the full
   `/serving-endpoints/chat/completions` operation. Models/media
   siblings derive from the operation root, never append after it.
2. **Status-only classification blamed the caller.** Semantic
   signals now win over status: auth (`API_KEY_INVALID` on 400,
   AI21 detail on 400, `PERMISSION_DENIED`, Bedrock exceptions,
   …) → 502 `upstream_auth` + credential rotation; quota
   (`insufficient_quota` on 429) → `QuotaExceeded`, not transient
   rate limit; context overflow → `ContextTooLong` on all
   dialects; `server_error` on 400 → 502 + next provider;
   content filter, model-not-found, throttling, overloaded,
   deadline and conflict likewise. Failover action, embeddings
   failover and media-passthrough failover all key off the
   semantic class, not the raw status.
3. **Unparsed error shapes** (`detail`, top-level
   `message`/`Message`/`__type`/`reason`, string `error`, Google
   `status`/`details[].reason`/`RetryInfo.retryDelay`, numeric
   codes, HTML/empty bodies) buried the message in a JSON blob or
   markup; all now extract a clean, sanitized message/param/code.
   The AWS `x-amzn-errortype` header is read on buffered,
   streaming, media and probe paths.
4. **Probe/discovery false-ok.** A 2xx non-models body (GitHub
   `200 OK`) reported `ok:true` with zero models; `ok` now
   requires a real models-list shape and the reply carries
   `classification` (`ok`/`auth`/`rate_limited`/`quota_exceeded`/
   `invalid_response`/…) plus a clean `error`. Bedrock
   `modelSummaries[].modelId` listings now discover (were silently
   zero).
5. **Media passthrough** returned a provider's raw 401 to the
   caller and never failed over on credential faults; auth/quota/
   server/model faults now fail over, and a final credential fault
   is translated (502 `upstream_auth` / 429 `insufficient_quota`)
   instead of blaming the caller. Caller-caused 4xx passthrough is
   unchanged.

## Dropped by design (Ali rule)

Incompatible/meaningless original parts are dropped entirely and
replaced by a compatible stronger equivalent; the drop is
documented here and is **not** a deletion blocker:

- **Voyage AI / Jina as chat providers**: they have no chat
  surface, so a chat preset was meaningless and every chat call
  would fail. Dropped as chat; the preset remains only as an
  embeddings base and now carries `"surface":"embeddings"` in the
  catalog (all other rows `"surface":"chat"`).
- **Raw upstream error passthrough for credential faults** and
  **status-only classification**: dropped; replaced by semantic
  classification + translated gateway errors (above).
- **`/v1` guessing for providers without a `/v1` segment**
  (Perplexity, GitHub Models, Databricks): dropped; presets carry
  the real full operation path.

## Mock proof

`tests/wave20_real_providers.rs` (L1, real sockets): 31 live-shape
classification rows, documented-shape rows (Gemini bad-key 400,
RetryInfo, quota, context ×3 dialects, Azure ×3, Bedrock ×3,
overloaded 529, Ollama string, secret scrubbing), preset endpoint
assertions, semantic-400 failover (Gemini auth + OpenCode server)
vs caller-400 return-immediately, probe `invalid_response`/`auth`
and Bedrock discovery.
