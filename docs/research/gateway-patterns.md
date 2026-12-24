# R1 — LLM Gateway Patterns (research, 2026-12-21)

## خلاصه فارسی

گیت‌وی فعلی ما (OpenAI/Anthropic، مسیریابی سلامت‌محور، circuit breaker،
credential pool، rate-limit، quota/cost-pressure، session affinity) پایهٔ خوبی
دارد، اما پنج لایهٔ استاندارد گیت‌وی‌های بالغ را ندارد: (۱) دفتر ثبت هر درخواست
و حسابداری دقیق هزینه شامل توکن‌های prompt-cache، (۲) کلید مجازی با بودجهٔ
سلسله‌مراتبی کلید/تیم/مدل، (۳) کش پاسخ (اول دقیق، بعد معناییِ اختیاری)،
(۴) خط لولهٔ guardrail برای PII/اسرار و prompt-guard، و (۵) سیاست مسیریابی
اعلانی (fallbackهای طبقه‌بندی‌شده + استراتژی‌های P2C/least-busy/cost + کنترل
به‌سبک OpenRouter + canary/A-B چسبنده). همه با Rust بومی و بدون Postgres/Redis
قابل پیاده‌سازی‌اند: حالت در حافظه + فایل append-only JSONL کنار `bugs.jsonl`.
از پروژه‌های MIT/Apache فقط الگو می‌گیریم؛ Helicone (GPL-3.0)، Kong Enterprise،
Cloudflare و OpenRouter (اختصاصی) فقط در سطح ایده/رفتار عمومی، بدون کپی کد.

**Top-5 پیاده‌سازی (به ترتیب):**
1. **Request ledger + cost accounting** — یک رکورد JSONL برای هر درخواست
   (توکن‌ها، cached/write، هزینه، تأخیر، cache-hit، کلید/تیم/مدل) + تجمیع در کنسول.
2. **Virtual keys + hierarchical budgets** — کلید `sk-…` هش‌شده، مدل‌های مجاز،
   سقف $/RPM/TPM در پنجرهٔ زمانی، سقف تیم روی همهٔ کلیدها، هشدار ۸۰٪.
3. **Exact response cache** (TTL + LRU + فقط درخواست قطعی) و سپس semantic cache
   اختیاری با embedding محلی/ارائه‌دهنده و آستانهٔ شباهت.
4. **Guardrails pipeline** — pre/post/during/logging-only؛ ماسک PII/اسرار با
   regex بومی، allow/deny prompt-guard، اقدام block/mask/log.
5. **Declarative routing policy** — fallback عمومی/context-window/content-policy،
   استراتژی‌های نام‌دار (weighted, P2C+PeakEWMA, least-busy, cost, usage)،
   شیء `provider{sort,order,only,ignore,max_price}` و canary/A-B چسبنده با هش.

---

## 0. Baseline: what our gateway already has (do not rebuild)

From `crates/gateway/src/{lib,routing,ratelimit,streaming,errors,validate,tools}.rs`:
OpenAI + Anthropic surfaces, error taxonomy/translation, token-bucket rate limits
(per key/provider, weighted), quota + cost-budget pressure flags, health scoring
(latency EMA + failure rate), weighted/priority ordering, rendezvous-hashing
session affinity, circuit breakers (closed/degraded/open), credential pools with
priority/weight, `cache_control` passthrough/validation, cached-token usage
surfacing (`prompt_tokens_details.cached_tokens`). Deps are minimal
(serde/serde_json/rustls) — every pattern below is specified dependency-light:
in-memory maps + append-only JSONL files, no Postgres/Redis requirement
(their absence is exactly what makes LiteLLM virtual keys "silently stop working").

**Confirmed gaps:** no response cache, no virtual keys/teams, no per-key spend
ledger, no guardrails/PII, no request analytics log, no named load-balancing
strategies, no fallback taxonomy, no A/B/canary, prompt-cache tokens surfaced
but not priced/accounted.

## 1. Licence map (what we may learn from, and how)

| Project | Licence | Rule for us |
|---|---|---|
| LiteLLM (BerriAI) | MIT core; `enterprise/` separate commercial | Learn patterns freely; attribute if any code ever adapted (we write native Rust anyway). Avoid enterprise-only feature specs copied verbatim. |
| Portkey gateway | MIT (OSS gateway; hosted/Prisma AIRS commercial) | Same as LiteLLM. |
| Kong Gateway core | Apache-2.0; most AI plugins Enterprise/Konnect | Core patterns OK; AI plugin behaviour = ideas only. |
| Cloudflare AI Gateway | Proprietary managed service | Behaviour/UX ideas only, no code exists to copy. |
| Helicone platform | Apache-2.0; Rust `ai-gateway` relicensed **GPL-3.0** (2025-11) | ⚠️ Do **not** copy/adapt Rust gateway code (copyleft). Algorithms (P2C, PeakEWMA, GCRA) are generic published techniques — implement from first principles. |
| OpenRouter | Proprietary hosted | API-shape ideas only (`provider` object semantics are public docs). |
| vLLM / SGLang | Apache-2.0 | Patterns OK; we are a gateway, not a serving engine — only prefix-affinity lessons apply (§8). |

## 2. LiteLLM — the feature checklist to match

MIT Python proxy; the reference for "team gateway" completeness.

- **Virtual keys + budgets:** proxy-issued `sk-…` per person/service/agent;
  each key: allowed model groups, $ budget + duration (e.g. $10/30d), RPM/TPM;
  team budget caps all its keys even if a key's own budget is higher.
  Needs Postgres + master key there; **native pattern for us:** store only
  `SHA-256(key)` + metadata in `keys.json` (atomic rewrite), spend counters in
  memory rebuilt from the ledger (§9.1) at startup. Key shown once at creation.
- **Model groups / deployments:** one public model name → N deployments
  (provider+key+region). This is the unit routing/fallback/cooldown act on.
  We have candidates/credential pools; formalise `model_group → Vec<Deployment>`.
- **Routing strategies** (`routing_strategy`): `simple-shuffle` (weighted random
  by weight/rpm/tpm, recommended default), `usage-based-routing-v2` (filter over
  TPM/RPM, pick lowest TPM usage; Redis cost warned), `latency-based-routing`
  (moving avg + `lowest_latency_buffer` so near-fastest share load),
  `least-busy` (fewest in-flight), `cost-based-routing` (cheapest by cost map).
  Per-model routing groups; `order` tiers tried lowest-first.
- **Fallback taxonomy (copy this idea):** general `fallbacks`,
  `context_window_fallbacks` (long prompt → long-context model),
  `content_policy_fallbacks` (refusal → permissive model), `default_fallbacks`
  catch-all; `max_fallbacks` (default 5), per-request/key disable.
- **Retries/cooldowns:** per-error-class `RetryPolicy` (e.g. auth=0, rate-limit=3
  exp-backoff, timeout=2); cooldown after `allowed_fails`/min (default 3, 5 s),
  immediate cooldown on 429/401/404/408 or >50% failures in a minute;
  per-error-class `AllowedFailsPolicy`. Our breaker covers part; add error-class
  thresholds + immediate-429 cooldown honouring `Retry-After`.
- **Cache:** exact (local/disk/redis/s3) keyed by whole-request hash; semantic
  (redis/valkey/qdrant) — docs admit semantic suits single prompts, fails on
  agent traffic. Lesson: exact first, semantic opt-in and scoped.
- **Guardrails:** `pre_call | post_call | during_call | logging_only` modes;
  built-in content filter, Presidio PII masking, third-party integrations.
- **Spend tracking / callbacks / Admin UI:** every call priced from a model cost
  map; logs to Langfuse/Helicone/etc. Lesson: cost map must be data (JSON),
  user-overridable, versioned — prices change monthly.

## 3. Portkey — config-as-data routing

MIT TypeScript gateway (~1.15.x OSS; commercial platform now Prisma AIRS).

- **Strategy objects nest:** `strategy.mode ∈ {single, fallback, loadbalance,
  conditional}`; a fallback can contain a load balancer containing a fallback,
  each with weights, `on_status_codes` triggers, circuit breaker. Closed schema:
  typos rejected, not ignored. **Native pattern:** one serde enum
  `RouteNode { Single, Fallback{targets,on_status}, LoadBalance{targets,weights},
  Conditional{rules} }` in config JSON; validate strictly (`deny_unknown_fields`).
- **Conditional routing:** route on metadata/params (e.g. `user.plan=pro` →
  premium model; prompt length → cheap model). Cheap, high value for us.
- **Retries:** ≤5, backoff 1/2/4/8/16 s, default codes 429/500/502/503/504(/529).
- **Guardrails:** sync (block; deny codes 246/446 in Portkey) vs async
  (log-only, zero added latency) — adopt the sync/async distinction, use
  standard 400/403 + our error taxonomy instead of exotic codes.
- **Cache:** simple + semantic (commercial/2.0); semantic limits (<8191 tokens,
  ≤4 messages) are a good safety bound to copy as policy.
- **Per-request config header:** whole routing config attachable per request —
  powerful but an abuse surface; allow only from virtual keys flagged `can_override`.

## 4. Kong AI Gateway — ordered plugin pipeline

Apache-2.0 core; AI plugins mostly Enterprise. Best lesson: **fixed pipeline order**.

Request path (plugin priorities): rate-limit (token/cost-aware) → request
transformer → **PII sanitizer** (20+ categories, 12 languages) → semantic prompt
guard → prompt guard (regex allow/deny) → prompt compressor → **semantic cache**
(hit = no upstream call) → proxy/load-balance; response path: semantic response
guard; logging feeds token/latency stats to file/OTel/Prometheus.

- **Token/cost rate limiting** (not just requests): quotas per consumer/model/
  window in tokens and $. We have weighted buckets — extend weight = estimated
  tokens pre-call, reconciled with actual usage post-call (reserve/settle).
- **Load-balancing strategies** incl. `lowest-usage` (by token/cost usage) and
  `semantic` (embedding similarity → domain model, threshold/distance metric).
- **Prompt compressor / decorator:** shrink or inject system prompt pre-call.
  Decorator is trivial and useful (enforce house system prompt per key/team).
- **AI RAG injector, MCP proxy:** out of scope now; note as future sections.

## 5. Cloudflare AI Gateway — managed-service UX patterns

Proprietary; core free. Patterns worth mirroring in our console:

- **Exact cache:** SHA-256(provider+endpoint+model+auth+body), TTL 60 s–1 month,
  per-request header override (`cf-aig-cache-ttl`), off by default. Note: keying
  on auth header prevents cross-tenant leaks — we key on virtual-key/team scope.
- **Per-request control headers** (`cf-aig-*`): skip cache, skip log, drop bodies,
  custom metadata (→ analytics dimensions), custom costs. Adopt `x-unified-*`
  equivalents; metadata tags are how per-feature cost attribution happens.
- **Dynamic routing:** conditions + percentage splits + per-route rate/budget
  limits (this is their A/B/canary). **Auto Router (beta):** cost/quality pick.
- **Spend/model-access policies, BYOK** (keys in secrets store, never in app),
  guardrails (Llama Guard categories flag/block/ignore per category), DLP profiles.
- **Logging/analytics:** prompt/response/provider/status/tokens/cost/duration per
  request; metadata-only mode; OTel/Logpush export. Privacy default matters:
  bodies off unless opted in.

## 6. Helicone — Rust performance + observability (GPL: ideas only)

- **P2C + PeakEWMA latency routing:** sample 2 candidates, pick lower
  `peak_ewma_latency × (in_flight+1)`. PeakEWMA: EWMA that jumps up fast on
  spikes, decays slowly — avoids herding onto a degrading provider. ~30 lines
  native; complements our health score. Also weighted and cost-optimised modes.
- **GCRA rate limiting** (generic cell rate algorithm): smooth shaping with burst
  tolerance, one timestamp per key — simpler state than token bucket, equivalent
  power. Limits by requests, tokens, or $ at global/router/key level. Named
  **routers** (`/router/prod`, `/router/dev`) each with own policy — nice console UX.
- **Exact cache** Redis/S3/in-memory, bucketed entries + seeds (multiple stored
  responses per key for temperature>0), cross-protocol (cache OpenAI, serve
  Anthropic) — we can do cross-protocol since we normalise internally.
- **Observability as product:** cost/latency/error dashboards, sessions, prompt
  versions, eval scores, HQL queries. For us: ledger + console aggregates first;
  sessions = group ledger rows by session id (we already pin sessions).

## 7. OpenRouter — per-request routing control surface

Proprietary hosted; the `provider` object is the best public API design here:

```json
{ "provider": { "order": ["Anthropic","OpenAI"], "only": [], "ignore": [],
    "sort": "price|throughput|latency", "allow_fallbacks": true,
    "require_parameters": true, "max_price": {"prompt": 1.0, "completion": 3.0},
    "data_collection": "deny", "zdr": true },
  "models": ["primary", "fallback-model"] }
```

- **Default routing:** weighted-random among near-best by *effective price*
  (folds in real cache-hit rate + input/output mix), throughput, TTFT, 429 rate,
  reliability, tool-call validity; inverse-square-of-price weighting; endpoints
  with outlier errors/429s paused, bursts temporarily cut share. This validates
  our health-score approach — add effective-price + TTFT + tool-validity signals.
- **Model suffixes:** `:floor` (cheapest), `:nitro` (fastest), `:free`, `:exacto`
  (tool-calling quality). Cheap UX: alias suffixes on our model names.
- **`models[]` cross-model fallback** billed at answering model; `require_parameters`
  (skip providers lacking a requested param — capability filtering); `max_price`
  hard cap; data-policy filters (`zdr`, `data_collection: deny`) — for us these map
  to per-provider flags in config (website models = no-ZDR by nature, label honestly).
- **Auto router:** fast decision model rates request, picks model+effort within
  allowed list/cost tier. Later phase; heuristic classifier first (length/tools/code).

## 8. vLLM / SGLang — serving patterns that translate to a gateway

Both Apache-2.0 GPU serving engines; we don't serve weights, but three ideas transfer:

1. **Prefix-cache affinity:** vLLM hashes each KV block with its prefix; SGLang
   RadixAttention keeps a radix tree of cached prefixes + cache-aware scheduling.
   Gateway analogue: hash the stable prefix (tools+system) and prefer the
   deployment/session that already holds it — our session affinity does this per
   session; extend to **prefix-hash affinity** so different sessions sharing a
   system prompt land on the same provider/key and hit its prompt cache.
2. **Continuous batching → request coalescing:** identical in-flight requests
   (same exact-cache key) should share one upstream call (singleflight), others
   await/clone the result. Big win for agent retries/parallel identical calls.
3. **Structured-output FSM / speculative decoding:** not gateway concerns; skip.
   (If a local-model section ever appears, revisit.)

### Prompt-cache accounting (provider-side, must price correctly)

- Anthropic: explicit `cache_control` breakpoints (≤4, order tools→system→
  messages), write 1.25× (5 min) / 2× (1 h), read 0.1× base input; usage fields
  `cache_creation_input_tokens`, `cache_read_input_tokens`, `input_tokens`
  (sum = true input). Below minimum prefix it silently doesn't cache.
- OpenAI: automatic (≥1024 tokens), read ~0.1× (newer) to 0.5× (older),
  `usage.prompt_tokens_details.cached_tokens` (+ `cache_write_tokens` newer),
  `prompt_cache_key` for routing/accounting separation.
- **Native pattern:** normalise usage into
  `{input_uncached, cache_read, cache_write, output, reasoning}` and price each
  from the cost map with per-model multipliers. Auto-insert Anthropic
  `cache_control` on tools/system blocks when prefix is large & stable
  (opt-in per key), and set OpenAI `prompt_cache_key = hash(team+prefix)`.
  Report cache-hit rate + $ saved in console — users love this number.

## 9. Native implementation specs (ranked)

Effort: S ≤1 day, M = 2–4 days, L ≥1 week (single agent, incl. tests).

### 9.1 Request ledger + cost accounting — Value ★★★★★ / Effort M
Append-only `usage.jsonl` (sibling of `bugs.jsonl`), one line/request:
`ts, req_id, key_id, team, session, model_group, deployment, provider, protocol,
status, error_kind, ttft_ms, latency_ms, tokens{in,cache_read,cache_write,out,
reasoning}, cost_micros, cache{exact|semantic|provider|miss}, fallback_chain[],
guardrail_actions[], metadata{}`. Bodies **not** stored (opt-in flag, truncated).
In-memory aggregates (per key/team/model/day) rebuilt by replay at startup;
console tables + `GET /v1/usage?group_by=…`. Cost map `prices.json` shipped +
user override; unknown model → cost `null`, never silently 0. Foundation for
budgets, A/B judging, cache-savings, monitor correlation.

### 9.2 Virtual keys + hierarchical budgets — ★★★★★ / M
`keys.json`: `{id, hash, label, team, models[], budget_micros, window_secs,
rpm, tpm, expires_at, disabled, can_override}`; teams likewise. Pre-call:
resolve key → check model allowlist → reserve estimated cost/tokens against
key **and** team windows (sliding window counters); post-call settle with actual
from ledger. Over budget → 429 `quota_exceeded` with reset time; 80% → warning
header `x-unified-budget-remaining`. Master key only for key CRUD (console/CLI).
Rotation = issue new + grace expiry on old. Never log raw keys.

### 9.3 Exact response cache (+ singleflight) — ★★★★☆ / S–M
Key = SHA-256(scope ‖ model_group ‖ canonical JSON of messages/tools/params).
Only when `temperature==0` (or seed set) and no tool side-effects expected;
TTL per model/key (default off → opt-in), LRU cap by entries+bytes, disk spill
optional JSONL. Headers `x-unified-cache: hit|miss|bypass`, request header to
skip. Singleflight: in-flight map key→waiters (continuous-batching analogue).
**Semantic cache (phase 2, ★★★☆☆ / L):** embed last user message (provider
embedding or local), cosine ≥ threshold (default 0.95) within same scope+model,
≤4 messages, no tools; store embedding+response; log hit similarity. Warn:
agent/multi-turn traffic mostly misses or false-hits — keep scoped & opt-in.

### 9.4 Guardrails pipeline — ★★★★☆ / M
Ordered stages mirroring Kong, modes from LiteLLM:
`pre: [rate/budget → pii_mask → prompt_guard → cache] → route →
post: [response_guard → pii_mask_out]`, each rule `{action: block|mask|log,
sync: bool}`. Native detectors (regex-free hand scanners or tiny patterns):
email, phone (incl. +93 Afghan numbers), card (Luhn), IBAN, API-key shapes
(`sk-…`, `ghp_…`, AWS), national-id-like digit runs; mask as `[PII:email:1]`
with per-request reversible map only if explicitly enabled (default irreversible).
Prompt guard: allow/deny keyword+regex lists per key/team; injection heuristics
("ignore previous instructions" family, fa/en) as log-only by default — false
positives must not break agents. Every action → ledger + monitor event.

### 9.5 Declarative routing policy — ★★★★☆ / M
Config `RouteNode` tree (Portkey) + strategy enum (LiteLLM/Helicone):
`weighted_shuffle | p2c_peak_ewma | least_busy | lowest_cost | lowest_usage |
priority`; fallback taxonomy (general/context_window/content_policy/default)
with `on_status_codes`; per-request `provider{}` object + `models[]` +
`:floor/:nitro` suffixes (OpenRouter); capability filter `require_parameters`
(tools/vision/json-mode/context ≥ needed). Keep current health score as the
default strategy's input — this is an interface + 3 small algorithms, not a rewrite.

### 9.6 A/B + canary + shadow — ★★★☆☆ / S (after 9.1)
Sticky bucket `hash(experiment‖key_or_session) % 10000 < pct_bp` (never per-request
random); variants = model/prompt-version/route-node; ramp 1→5→25→50→100, rollback
= set pct 0. Shadow mode: duplicate to variant, discard response, **stub
side-effecting tools**, ledger both with `shadow:true`. Judge offline from ledger
(cost/latency/error/refusal), optional LLM-judge later. Cloudflare percentage
splits + Portkey canary are the same mechanism with different labels.

### 9.7 Smaller wins (batch them)
Prefix-hash affinity (§8.1) ★★★★/S · auto `cache_control` injection ★★★★/S ·
prompt decorator per team ★★★/S · conditional routing rules ★★★/S ·
`x-unified-metadata` tags ★★★/S · OTel/Prometheus export of ledger aggregates
★★★/M · semantic routing to domain models ★★/L · auto-router classifier ★★/L ·
prompt compression ★★/M (risky, lossy) · MCP gateway ★★/L (separate lane).

## 10. Priority matrix

| # | Capability | Value | Effort | Depends on |
|---|---|---|---|---|
| 1 | Ledger + cost/prompt-cache accounting | ★★★★★ | M | — |
| 2 | Virtual keys + hierarchical budgets | ★★★★★ | M | 1 |
| 3 | Exact cache + singleflight | ★★★★☆ | S–M | 1 (savings metric) |
| 4 | Guardrails PII/prompt-guard pipeline | ★★★★☆ | M | 1 (audit) |
| 5 | Declarative routing + fallback taxonomy | ★★★★☆ | M | — |
| 6 | Prefix affinity + auto cache_control | ★★★★☆ | S | 1 |
| 7 | A/B/canary/shadow | ★★★☆☆ | S | 1, 5 |
| 8 | Semantic cache / semantic routing | ★★★☆☆ | L | 3, embeddings |
| 9 | OTel/Prometheus export | ★★★☆☆ | M | 1 |
| 10 | Auto-router, compression, MCP gateway | ★★☆☆☆ | L | 5 |

**Anti-patterns to avoid:** requiring Postgres/Redis for core features
(LiteLLM pain); semantic cache on agent traffic by default; guardrails that
block on heuristics; storing prompt bodies by default; exotic deny status codes;
copying GPL (Helicone Rust) or Enterprise (Kong) code — patterns only, native Rust.

## Sources
LiteLLM/Portkey/Kong/Cloudflare/Helicone/OpenRouter/vLLM/SGLang docs & repos
and 2026 comparison guides consulted 2026-12-21, incl.:
futurecraft.pro/blog/litellm-guide · api7.ai/litellm-vs-helicone ·
github.com/Portkey-AI/gateway · developer.konghq.com/ai-gateway ·
developers.cloudflare.com/ai-gateway/features · helicone.ai/blog/top-llm-gateways-comparison-2025 ·
honeyhive.ai/learn/openrouter · tensorcore.si/vllm-vs-sglang ·
su8.codes/blog/prompt-caching-api-guide. Licence statements per repos/docs above;
verify before any code adaptation (none planned — native implementation).
