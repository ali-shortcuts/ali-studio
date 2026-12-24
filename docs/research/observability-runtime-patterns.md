# Observability + local AI runtime patterns (research lane R6)

Date: 2026-12-21 · Scope: research only, no source changes. Licence-respecting,
native-Rust-first, single-binary, local-first. Every pattern below is judged
against what already exists in this repo, not against a greenfield design.

## خلاصهٔ فارسی

مانیتور فعلی (`bugs.jsonl`) از قبل ستون فقرات درستی دارد: `seq`، زمان،
بخش/سایت/نوع/عملیات، جفت start/finish/error، `correlation_id` و والد علّی،
مدت، علت ساخت‌یافته با دسته و اعتماد، حذف رازها و متن پرامپت، چرخش فایل و
خودممیزی. پس نباید سیستم تازه‌ای ساخت؛ باید روی همین فایل، لایه‌های خواندن و
نمایش اضافه کرد. پنج کار پرارزش‌تر: ۱) گروه‌بندی خطاهای تکراری با fingerprint
مثل Sentry (هزار خطای یکسان = یک «issue» با شمارش)، ۲) آبشار trace در کنسول از
روی همین correlationها، ۳) خروجی Prometheus در `/metrics` با کد دستی و بدون
وابستگی تازه، ۴) اندپوینت `/v1/embeddings` از مسیر providerهای موجود و سرورهای
محلی (Ollama/llama-server) + حافظهٔ برداری با جست‌وجوی دقیق، و ۵) نسخه‌بندی
پرامپت با برچسب production و پیوند نسخه به مانیتور. خروجی OpenTelemetry مفید
است ولی برای کاربر محلیِ تنها اولویت ششم است و باید feature-gated و خاموشِ
پیش‌فرض باشد. هیچ‌کدام نباید متن پرامپت/پاسخ یا راز را ثبت کنند و هیچ مدل یا
وزنه‌ای نباید داخل باینری بیاید.

## 1. What already exists (ground truth from the code)

- **Monitor** — `crates/core/src/bug_monitor.rs` (~3.2k lines): one append-only
  `bugs.jsonl` for all sections. Each event: monotonic `seq`, `ts_ms`,
  `section`/`site`/`kind`/`operation`, `phase` start|finish|error,
  `correlation_id` + `parent_correlation_id`/`caused_by_seq`, `duration_ms`,
  `outcome`, structured `cause` (stable code + category + retryable + HTTP
  status + classification confidence + matched rule), bilingual `next_step`.
  Privacy is structural: secrets/cookies/prompt/reply text are never stored;
  free text is redacted, secret-named detail keys are refused, prompt content
  can only attach as a `TextFingerprint` (lengths + truncated SHA-256).
  Rotation at 16 MiB × 3, torn-line isolation, `sync_data` appends, and an
  audit loop (`audit_events`/`self_check`) that detects seq gaps, orphan
  closes, stale opens, taxonomy violations, low-confidence causes and resolves
  causality chains to root causes. Summary rendering lives in
  `crates/core/src/validate.rs`.
- **Console/admin** — `crates/unified/src/main.rs`: embedded fa/en RTL-aware
  HTML console at `/console`, loopback-only admin JSON (`/admin/status`,
  `/health`, `/models`, `/monitor`, `/monitor/tail`, `/doctor`, `/config`,
  `/usage`, `/live`, `/circuit-breaker`), Host/Origin gates, every route
  itself monitored. Live in-process counters (per-route ok/error, usage,
  shadow circuit breaker) already exist in `LiveState`.
- **Gateway** — routes are only `GET /health`, `GET /v1/models`,
  `POST /v1/chat/completions`, `POST /v1/messages`. No `/v1/embeddings`,
  no `/metrics`, no trace export.
- **Memory** — orchestration provenance memory (`memory.jsonl`, hash-chained
  records with source/confidence/supersede chains in `checkpoint.rs`) with
  substring search (`search_current`). No embeddings, no vector index.
- **Dependency posture** — core/orchestration/website/scanner depend only on
  `serde`/`serde_json`; gateway/news add rustls. This leanness is a feature:
  any observability/runtime addition that drags in a large crate tree or a
  native library must be optional and feature-gated, or hand-rolled.

**Consequence:** the missing pieces are almost all *read-side* (grouping,
waterfall, metrics rendering, export) plus one *gateway* surface
(embeddings). The write-side schema needs at most a few optional fields.

## 2. Patterns researched

### 2.1 OpenTelemetry: traces / metrics / logs model

OTel is the vendor-neutral standard (Apache-2.0, CNCF): a **trace** is a tree
of timed **spans** (name, start, duration, attributes, events, status,
parent), **metrics** are counters/gauges/histograms aggregated over time, and
**logs** are timestamped records correlated to spans by trace/span id.
Transport is OTLP (gRPC :4317 or HTTP :4318) to a collector/backend; context
propagates via W3C `traceparent`. The GenAI semantic conventions
(`gen_ai.operation.name`, `gen_ai.provider.name`, `gen_ai.request.model`,
`gen_ai.usage.input_tokens`/`output_tokens`, duration and
time-to-first-chunk histograms, span kinds for chat/embeddings/retrieval/
tool/agent) are still marked **Development** stability, so attribute names
can be renamed — pin them behind one mapping table, and keep message content
off by default (OTel itself treats content capture as opt-in).

Mapping to this repo is nearly 1:1: an operation guard pair
(start→finish/error) *is* a span; `correlation_id` ≈ span id,
`parent_correlation_id` ≈ parent span, the root ancestor ≈ trace;
`cause.code` ≈ `error.type`; section/site/kind ≈ span attributes. What is
missing for real OTel interop: 128-bit trace id / 64-bit span id in hex,
span *events* (stream first chunk, retry, breaker trip), a resource block
(`service.name`, two-number `service.version`), and an exporter.

Rust reality: `opentelemetry` + `opentelemetry_sdk` + `opentelemetry-otlp`
are Apache-2.0, but the traces API/SDK/exporter are still Beta upstream and
the dependency tree (tonic/prost or reqwest) is heavy next to this repo's
serde-only core. `tracing-opentelemetry` (MIT) only helps if the code were
instrumented with `tracing`, which it is not. **Recommendation:** do not adopt
the SDK. Hand-roll an OTLP/HTTP-JSON exporter (the JSON encoding of OTLP is
plain serde work) behind a Cargo feature, off by default, opt-in endpoint.
That keeps the default binary unchanged and the licence clean.

### 2.2 Langfuse / LangSmith: LLM tracing shape

Both model an agent run as a **trace** containing nested **observations**
typed as generation / tool / retriever / embedding / span / event, each with
model, token usage, cost, latency and scores; traces group into sessions;
prompts are versioned and *linked* to the generations that used them, so
latency/cost/error can be broken down per prompt version. Langfuse core is
MIT (except `ee/` folders) and self-hostable, but its stack is
Postgres+ClickHouse+Redis+S3 — far too heavy to embed in a single local
binary. LangSmith is proprietary (SDKs open, backend closed, self-hosting
enterprise-only). **Take the data model, not the product:** observation types
map onto existing `kind` values (dispatch/reply→generation, tool→tool,
future retrieval/embedding kinds), and both platforms ingest OTel — so the
§2.1 exporter is also the Langfuse/LangSmith integration, with zero lock-in.
Datasets/evals/scores are a later lane; the cheap win now is recording
token usage + prompt version on generation events (see §3.5).

### 2.3 Prometheus exposition

The text exposition format is deliberately boring: `# HELP`/`# TYPE` lines
plus `metric_name{label="value"} number` samples, counters suffixed
`_total`, histograms as `_bucket{le="…"}`/`_sum`/`_count` families,
`Content-Type: text/plain; version=0.0.4`. Apache-2.0, and implementing the
*format* needs no library at all — it is string rendering from counters that
`LiveState` and the monitor summary already maintain. The one real hazard is
**label cardinality**: labels must come from bounded vocabularies only
(section, site, kind, operation, outcome, cause category, route template,
provider). Never correlation ids, never free text, model names only if the
registry is bounded (it is). llama-server exposing `/metrics` in this format
is the local-runtime precedent.

### 2.4 Sentry: issue grouping / fingerprinting

Sentry's core trick: every error event gets a **fingerprint** (custom rule >
in-app stack frames > exception type+value > message template, with volatile
parts normalised away); events sharing a fingerprint collapse into one
**issue** with count, first/last seen, affected releases/users, and a
resolved/ignored lifecycle; an issue that reappears after resolution is a
regression. This is exactly what `bugs.jsonl` lacks today: summaries count
cause codes, but 500 identical `SITE_REFUSED_HTTP_418` events from one site
are still 500 lines Ali must eyeball. **Licence warning:** Sentry server is
FSL-1.1 (source-available, converts to Apache-2.0 after two years, competing
use barred) — not OSI open source. Implement the *concept* clean-room from
the public behaviour description; copy no code or rule files. Our structured
cause codes make grouping easier than Sentry's stack-trace heuristics: the
fingerprint can be a hash of normalised structured fields, no message parsing
needed in the common case.

### 2.5 Local model runtimes: llama.cpp / Ollama / LM Studio

All three centre on **GGUF** weights and expose an OpenAI-compatible local
server including `/v1/embeddings` and `/v1/models`: llama.cpp `llama-server`
(MIT; native `/embedding`, `/reranking`, `/slots`, Prometheus `/metrics`,
continuous batching, every quantisation/backend), Ollama (MIT; model library
with named tags, background service on :11434, native `/api/embed` plus
`/v1/*`, Modelfile import of GGUF, keep-alive load/unload), LM Studio
(proprietary app, MIT `lms` CLI; GUI model browser, JIT loading, optional
API tokens). Patterns worth copying regardless of engine: a **model
registry** (name, path, sha256, quant, context, capabilities
chat/embedding/rerank, pooling type, licence), **load-on-demand with idle
TTL unload**, a **bounded slot/queue** model for concurrency, health +
loaded-model introspection, and loopback-by-default with explicit opt-in to
bind wider (plus auth before doing so). **Weights are licensed separately
from every engine** — a GGUF file's licence is the model publisher's, and
some tokenizers carry their own terms; the registry must record licence per
model and downloads must be opt-in with hash verification. Never bundle
weights in the binary/installer.

Three integration tiers for this tool, in order of preference:
1. **External local server as a gateway provider** (Ollama/llama-server/
   LM Studio base URL): zero binary growth, works today for chat and
   embeddings, user manages models. This is the v0.1-correct answer.
2. **In-process embeddings only** via `fastembed` (Apache-2.0, ONNX via
   `ort`, synchronous, multilingual-e5 small/base/large supported): feature-
   gated; pulls a native ONNX runtime and model download on first use.
3. **In-process GGUF** via `llama-cpp-2` (MIT/Apache-2.0 bindings over MIT
   llama.cpp): one engine for chat+embedding+rerank, but a C++ build,
   per-platform backend features (CUDA/Metal/Vulkan…), and pooling-type
   pitfalls (embedding mode and pooling must match the model, e.g. mean for
   E5/BERT-family, last-token for Qwen3-Embedding). Later, if ever, and only
   feature-gated so the default build stays pure Rust.

### 2.6 Vector search for memory/RAG: sqlite-vec, HNSW, exact

- **Exact brute-force cosine** in plain Rust over `f32` vectors: no
  dependency, exact results, trivially correct deletion/supersede handling.
  At 384 dims, 50k records ≈ 77 MB raw vectors and a scan is tens of
  millions of multiply-adds — milliseconds. This covers personal memory/RAG
  scale for a long time.
- **sqlite-vec** (MIT/Apache-2.0, pure-C SQLite extension, `vec0` virtual
  tables): attractive *only if* SQLite is adopted for other reasons; stable
  releases are brute-force KNN (no HNSW), pre-v1 with breaking changes
  expected, and it adds a C dependency + a second store beside the JSONL
  provenance memory.
- **HNSW** (`hnsw_rs` pure Rust MIT/Apache-2.0; USearch Apache-2.0 C++ core):
  approximate nearest neighbours for >~100k vectors or strict latency.
  Costs: index persistence format, awkward deletion (tombstones/rebuild),
  recall tuning. Premature now; keep the store interface ANN-ready.

Retrieval quality matters more than the index: hybrid keyword (BM25-ish over
the existing substring search) + vector, fused with reciprocal-rank fusion;
metadata filters (source, section, time, superseded-excluded); chunking with
provenance record ids; and an **index namespace keyed by embedding
model+dimension+pooling+prefix scheme** so changing models re-embeds instead
of silently mixing vector spaces. For Persian text, a multilingual model is
mandatory (multilingual-e5 family; note E5 needs `query:`/`passage:`
prefixes) and fa retrieval quality must be live-tested, not assumed.

### 2.7 Prompt management / versioning

Langfuse/LangSmith pattern, shrunk to local files: each prompt is an
immutable version (content hash as id, monotonic version number), named,
with movable **labels** (`production`, `staging`) as pointers so rollback is
a pointer move, not a redeploy; variables declared with a small schema;
fa/en variants as separate versions of one name; diff between versions;
client-side cache. The observability link is the point: every generation
event records `prompt_name` + `prompt_version` + content hash (never the
text — the monitor's existing privacy rule), enabling per-version
error/latency/token breakdowns and safe A/B by label. Storage: plain files
under the data dir (git-friendly TOML/JSON per prompt + a labels file),
append-only version history mirroring the provenance-memory style.

## 3. Missing pieces, designed against the current code

### 3.1 Issue fingerprint grouping in the monitor — value: very high, effort: S–M

Read-side only; `bugs.jsonl` format unchanged.

- `fingerprint(event) -> String`: SHA-256 (already used for
  `TextFingerprint`) over a versioned tuple, precedence:
  1. explicit `details.fingerprint` if a section sets one (Sentry's custom
     rule equivalent);
  2. root-cause code (via existing causality resolution) + section + site +
     kind + operation;
  3. cause category + HTTP status class when the code is low-confidence;
  4. normalised operation alone as last resort.
  Normalisation strips volatile tokens (digits, ids, paths, URLs) from any
  free-text ingredient; structured codes need none. Store
  `grouping_version` with aggregates so a future algorithm change re-groups
  cleanly instead of corrupting history.
- Aggregation (`/admin/monitor/issues`, console panel, CLI summary):
  per fingerprint — count, first/last `seq`+`ts_ms`, sections/sites/models
  affected, retryable share, one representative event, sparkline of counts
  per hour/day, and **regression flag** (seen again after `resolved_at` or
  after a version bump).
- Lifecycle sidecar `issues.json` next to `bugs.jsonl` (never inside it):
  fingerprint → status open|resolved|ignored|snoozed-until, note, resolved
  in version. The monitor file stays append-only truth; triage state is
  separate and disposable.
- Audit integration: `self_check` gains "new fingerprint since last check"
  and "resolved issue regressed" findings — this is the alerting primitive
  Ali actually needs when he sends the file back.

### 3.2 Trace waterfall in the console — value: high, effort: S–M

Derivable today from start/finish pairs + `parent_correlation_id`; no schema
change for v1.

- `GET /admin/traces?limit=&section=&outcome=` — recent root operations
  (no parent, or parent absent from file) with duration, outcome, span
  count, error count.
- `GET /admin/traces/<root_correlation_id>` — span tree: each span's
  section/site/kind/operation, offset and duration relative to root,
  outcome/cause, details allowlist. Orphans and abandoned (dropped-guard)
  spans rendered explicitly — they are diagnostic gold, not noise.
- Console: horizontal bars (pure HTML/CSS in the existing embedded page,
  RTL-aware), error spans highlighted, click → event detail, critical-path
  emphasis (longest chain), fa/en labels. Live tail already exists; the
  waterfall is the drill-down it lacks.
- Schema additions worth making when touching the guard anyway (optional
  fields, backward compatible): `trace_id` (32 hex) + `span_id` (16 hex)
  alongside correlation ids, and span **events** (`first_chunk`, `retry`,
  `breaker_open`) as point events carrying the parent correlation id. These
  make §3.4 export lossless later.

### 3.3 Prometheus `/metrics` — value: high, effort: S

Hand-rendered text exposition from `LiveState` + monitor aggregates; same
loopback/Host gate as admin; scrape requests themselves not monitored (avoid
self-noise recursion).

- `unified_http_requests_total{route,method,outcome}`,
  `unified_http_request_duration_seconds{route}` histogram,
  `unified_operations_total{section,kind,outcome}`,
  `unified_operation_duration_seconds{section,kind}` histogram,
  `unified_errors_total{section,cause_category}`,
  `unified_provider_requests_total{provider,outcome}`,
  `unified_circuit_breaker_open{provider}` gauge,
  `unified_tokens_total{provider,direction}` (once usage is recorded),
  `unified_monitor_events_total`, `unified_monitor_missed_writes_total`,
  `unified_uptime_seconds`, `unified_build_info{version}` gauge = 1.
- Cardinality guard: label values only from the bounded vocabularies above;
  unknown values bucket to `other`. HELP/TYPE for every family, `_total`
  suffix on counters, seconds (not ms) for durations.

### 3.4 OTel export — value: medium (high for interop), effort: M

Feature-gated (`otel` Cargo feature), off by default, explicit opt-in
endpoint in config; default binary byte-identical in behaviour.

- Exporter: hand-rolled OTLP/HTTP JSON (`/v1/traces`, `/v1/metrics`,
  `/v1/logs`) via the existing rustls stack; bounded in-memory queue,
  batching, drop-with-counter on overflow, **never blocks or fails a chat**;
  export failures recorded in the monitor throttled (one cause event per
  backoff window, not per span).
- Mapping table in one module: span name `{kind} {operation}`, attributes
  `gen_ai.operation.name/provider.name/request.model/usage.*` for generation
  spans, `error.type` = cause code, section/site as attributes; resource
  `service.name=unified`, `service.version` two-number form. Content
  attributes never emitted (privacy rule wins over semconv completeness).
- Ingress/egress `traceparent` on gateway HTTP so a caller's trace joins
  ours; sampling parent-based with a config ratio, errors always sampled.
- This single exporter unlocks Jaeger/Tempo/Grafana and Langfuse/LangSmith
  ingestion without embedding any of them.

### 3.5 Prompt versioning + usage recording — value: high, effort: S–M

- `prompts/` in data dir: one file per prompt name, append-only versions
  (`version`, `hash`, `lang`, `variables[]`, `text`, `created_ms`, note),
  `labels.json` pointers (`production`/`staging` → version). CLI + admin
  read endpoints; console diff view later.
- Gateway/orchestration resolve `name@production` (or pinned `name@3`),
  render variables, and stamp monitor details `prompt_name`,
  `prompt_version`, `prompt_hash` — hash only, consistent with
  `TextFingerprint` privacy.
- Record token usage on generation finish events (`input_tokens`,
  `output_tokens`, provider-reported where available, absent otherwise —
  never fabricated): feeds §3.3 token counters, per-prompt-version and
  per-model cost/latency tables in `/admin/usage`, and OTel `gen_ai.usage.*`.

### 3.6 `/v1/embeddings` endpoint — value: high, effort: S–M (provider-routed)

Route through the existing gateway provider machinery first; local runtime
is then just a provider whose base URL is Ollama/llama-server/LM Studio.

- Request: `{model, input: string | string[], encoding_format?: float|base64,
  dimensions?: int}`. Validate: non-empty inputs, batch cap (e.g. 256 local,
  provider cap remote), per-input length cap, unknown model → OpenAI-shaped
  error. `dimensions` honoured only when the model supports truncation
  (Matryoshka) — otherwise reject rather than silently truncate; if
  truncating, re-normalise.
- Response: `{object:"list", data:[{object:"embedding", index, embedding}],
  model, usage:{prompt_tokens,total_tokens}}`, order preserved by `index`.
- `/v1/models` gains a capability field (`chat`/`embedding`) so clients can
  discover embedding models; rate limiting and circuit breaking reuse the
  chat path; monitor kind `embedding` (new `EventKind`, taxonomy updated)
  with input recorded only as length + `TextFingerprint`.
- Provider capability flag in config: which providers/models serve
  embeddings, so routing never sends an embedding request to a chat-only
  website model (fail closed, per project rule).

### 3.7 Local embeddings + vector memory — value: high, effort: M (tier 1) / L (in-process)

- **Tier 1 (do first):** embedding provider = local server (§2.5 tier 1) or
  any OpenAI-compatible remote; vector store = exact cosine in Rust.
  Storage: append-only `vectors.jsonl` (or compact binary sidecar) keyed by
  provenance record id / chunk id, with namespace
  `model+dim+pooling+prefix` in every row; superseded records excluded at
  query time via the existing supersede chains; rebuild = re-embed current
  records into a new namespace, old namespace kept until verified.
- Retrieval API internal to orchestration: `recall(query, k, filters)` =
  embed query → exact cosine top-k + keyword search → RRF fusion →
  provenance-carrying results (source, confidence, record id). Monitored as
  kind `retrieval` with counts/latency, never query text.
- **Tier 2 (feature-gated, later):** `fastembed` ONNX in-process for
  offline/no-server use, multilingual-e5-small default candidate, model
  downloaded opt-in with sha256 pin and licence recorded. **Tier 3:**
  `llama-cpp-2` GGUF only if in-process chat is ever wanted; pooling type
  per model in the registry, live-verified against known vectors.
- **Scale trigger for HNSW:** only when exact scan measurably hurts
  (>~100k vectors or p95 recall latency budget exceeded in live proof);
  then `hnsw_rs` behind the same store interface. sqlite-vec only if
  SQLite enters the stack for independent reasons.

## 4. Ranked backlog (value / effort)

Effort: S ≈ days, M ≈ 1–2 weeks, L ≈ multi-week, including tests and live
proof. All items preserve: no prompt/reply/secret text in telemetry,
loopback-only admin surface, fail-closed routing, two-number versions.

| # | Item | Value | Effort | Risk / notes |
|---|------|-------|--------|--------------|
| 1 | Issue fingerprint grouping + `issues.json` lifecycle + console panel (§3.1) | Very high — turns `bugs.jsonl` floods into a triage list; directly serves Ali's send-the-file-back loop | S–M | Read-side only; grouping_version guards algorithm changes |
| 2 | Trace waterfall in console from existing correlation ids (§3.2) | High — particle-level diagnosis becomes visual; zero schema change for v1 | S–M | Orphan/abandoned spans must render, not hide |
| 3 | Prometheus `/metrics`, hand-rendered (§3.3) | High — standard scraping/alerting, llama-server precedent | S | Cardinality discipline is the whole game |
| 4 | `/v1/embeddings` via providers incl. local servers (§3.6) | High — unlocks RAG/memory and OpenAI-client compatibility | S–M | Capability routing must fail closed for chat-only models |
| 5 | Prompt versioning + token-usage recording (§3.5) | High — rollback, per-version quality/cost, fa/en variants | S–M | Hash-only in monitor; labels are pointers |
| 6 | Vector memory: exact cosine + hybrid recall over provenance memory (§3.7 tier 1) | High — semantic memory/RAG, fully local | M | Needs fa live-proof of embedding model; namespace on model change |
| 7 | OTel OTLP/HTTP-JSON export, feature-gated (§3.4) | Medium — interop with Jaeger/Grafana/Langfuse/LangSmith | M | GenAI semconv still Development; pin mapping; off by default |
| 8 | In-process embeddings via fastembed/ONNX, feature-gated (§3.7 tier 2) | Medium — offline without a local server | M–L | Native runtime + model download; binary size; per-platform proof |
| 9 | Model registry + load/unload/slots for local servers (§2.5) | Medium — LM Studio/Ollama-grade local UX over external engines | M | Licence + sha256 per model; auth before non-loopback bind |
| 10 | HNSW index (`hnsw_rs`) behind store interface | Low now — only past ~100k vectors | M | Deletion/persistence complexity; wait for measured need |
| 11 | In-process GGUF chat+embedding via `llama-cpp-2` | Low now — external servers cover it | L | C++ build matrix, backend features, pooling pitfalls |

Explicitly **not** recommended: embedding Langfuse (heavy stack) or Sentry
(FSL licence, heavy stack) or LangSmith (proprietary); adopting the OTel
Rust SDK / `tracing` re-instrumentation; sqlite-vec without an independent
SQLite decision; bundling model weights; recording prompt/reply content for
"tracing completeness" (breaks the monitor's core privacy guarantee).

## 5. Licence notes

| Component | Licence | Use here |
|---|---|---|
| OpenTelemetry spec, OTLP, Rust crates | Apache-2.0 | Implement OTLP/HTTP-JSON by hand; SDK optional |
| Prometheus format / project | Apache-2.0 | Render format directly, no library needed |
| Langfuse core (`ee/` excluded) | MIT (ee: commercial) | Pattern only; ingest via OTel if user runs it |
| LangSmith | Proprietary (SDKs open) | Pattern only; never embed |
| Sentry server | FSL-1.1 → Apache-2.0 after 2 years (not OSI) | Clean-room concept only, no code/rules copied |
| llama.cpp / llama-server | MIT | External provider now; `llama-cpp-2` MIT/Apache-2.0 later |
| Ollama | MIT | External provider |
| LM Studio app (`lms` CLI: MIT) | Proprietary app | External provider only |
| fastembed (Rust) | Apache-2.0 | Feature-gated tier 2; `ort`/ONNX Runtime native dep |
| sqlite-vec | MIT/Apache-2.0 | Only if SQLite adopted independently |
| hnsw_rs | MIT/Apache-2.0 | Only past measured scale need |
| USearch | Apache-2.0 (C++ core) | Alternative to hnsw_rs |
| Model weights (GGUF/ONNX) | Per-model, separate from engine; some tokenizers have own terms | Opt-in download, sha256 pin, licence recorded in registry, never bundled |

## 6. Sources (checked 2026-12-21)

- OpenTelemetry GenAI conventions & stability:
  https://aitanyan.com/wiki/concepts/opentelemetry-genai/
- Langfuse vs LangSmith (licence, prompt versioning, tracing model):
  https://langfuse.com/compare/langsmith ·
  https://output.ai/blog/langfuse-vs-langsmith-comparison
- Sentry grouping + FSL licence: https://cloudparts.dev/technologies/sentry/
- Prometheus exposition format:
  https://next.prometheus.io/docs/instrumenting/exposition_formats/
- Local runtimes compared (GGUF, endpoints, licences):
  https://huiahub.com/blog/llama-cpp-vs-ollama-vs-lm-studio
- OpenAI embeddings API shape:
  https://developers.openai.com/api/reference/resources/embeddings/methods/create
- sqlite-vec / USearch / HNSW landscape:
  https://www.xerj.org/compare/usearch-vs-sqlite-vec-2026 ·
  https://d-central.tech/self-hosted-vector-databases/ ·
  https://docs.rs/crate/hnsw_rs/0.1.14
- fastembed (Rust, ONNX, multilingual-e5): https://docs.rs/crate/fastembed/7.8.0
- llama-cpp-2 embeddings/pooling notes: https://faun.dev/toolbox/llama-cpp-2/review/
