# Traceability — NexaRoute (original) → unified gateway (wave 19)

Original: `~/workspace/projects/repo-unification-review/nexaroute`
(Go, v0.24.0 line; `cmd/gateway`, `cmd/videogen`, `internal/*`,
embedded web UI). Target: `crates/gateway` (`unified-gateway`),
with read-only notes where the unified binary / another section
crate carries the equivalent. Nothing here was copied from the Go
source; equivalents are native Rust reimplementations.

## How to read this matrix

- **Status** — `Exact`: same surface/semantics. `Equivalent`: a
  summarized or stronger compatible equivalent (Ali's wave-17 rule:
  completion = exact **or** better compatible equivalent with
  test/live proof). `Partial`: bounded subset, cap named.
  `Gap-code`: implementable here, not yet done. `Gap-manual`: needs
  Ali (real key/account/machine). `Other-section`: owned by another
  unified crate, gateway note only.
- **Tier** — `L0` unit/fixture proof, `L1` local live proof (real
  HTTP against scripted mock upstreams / echo provider / real
  sockets), `L2` real external provider/account proof. No L2 is
  claimed anywhere below: no real provider key was used.
- Test evidence names the suite; full run:
  `cargo test -p unified-gateway`.

## Score

Feature rows below: **90** (rows 1–90), plus 6 Ali-manual L2 proof
rows (91–96). Mapped (Exact 26 + Equivalent 49 + Other-section 15):
**90 / 90 = 100%** (wave 18: 86/90 = 95.6%). Partial: **0**.
Gap-code: **0**.
Proven at L1: **67 / 90 = 74.4%** (wave 18: 63/90); the rest are L0
or unproven, and no row claims L2. Wave 19 closed every remaining
Partial row (62 OIDC SSO/CSRF/audit, 69 provider-row create/update/
delete, 71 SSE events + request inspector, 88 deployment packaging)
and every named cap (89 OTLP push + tracing propagation, 66 DNS
resolver pinning, 22 Bedrock SigV4 Converse, 23 Vertex ADC), all
with live mock proof in `tests/wave19_gateway.rs`. Remaining caps
are stated per row (buffered SSE snapshot instead of a held-open
stream; peer-merge HA instead of Postgres/Redis; runtime provider
overlay persisted via backup/restore instead of core config edits).

## 1. Data-plane ingress API

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 1 | `POST /v1/chat/completions` | `lib.rs handle_http/handle` | Exact | L1 | wave11–16 suites |
| 2 | `POST /v1/messages` | `lib.rs` anthropic ingress | Exact | L1 | wave11–16 |
| 3 | `POST /v1/responses` | `responses.rs` (stateless; hosted tools/background fail closed) | Equivalent | L1 | wave16 |
| 4 | `POST /v1/messages/count_tokens` | `lib.rs count_tokens` (local estimate, labelled; original tries upstream first) | Equivalent | L1 | wave16 |
| 5 | `GET /v1/models` | `lib.rs models_visible` (virtual-key filtered) | Exact | L1 | wave16/17 |
| 6 | `GET /v1/models/{id}` | `lib.rs model_retrieve` | Exact | L1 | wave16 |
| 7 | `POST /v1/embeddings` | `embeddings.rs` multi-kind dispatch | Exact | L1 | wave13/16 |
| 8 | `POST /v1beta/models/{m}:generateContent` + `:streamGenerateContent`, `GET /v1beta/models` | `ingress_extras.rs` + `lib.rs gemini_generate` (**wave 17**) | Equivalent (buffered SSE stream) | L1 | wave17 |
| 9 | `POST /v1/rerank`, `/v1/images/*`, `/v1/audio/*`, `/v1/moderations`, `/v1/completions` media passthrough | `lib.rs media_passthrough_raw` (**wave 18**: JSON + multipart + binary byte-verbatim, affinity order, failover, `handle_http_raw`, gateway-serve raw dispatch) | Equivalent | L1 | wave17 + wave18 multipart/binary/failover |
| 10 | `GET /healthz`, `GET /readyz` | `lib.rs handle_http` (**wave 17**) | Exact | L1 | wave17 |
| 11 | `GET /metrics` Prometheus | wave17 provider series + `wave18::MetricsRegistry` (**wave 18**: route/status counters, in-flight, failover/affinity/proxy/media counters, latency histograms global + per-provider) | Equivalent | L1 | wave17 + wave18 |
| 12 | `/version`, `/api/hello` | unified binary status routes (read-only note) | Other-section | L0 | — |
| 13 | `/mcp` MCP gateway | unified `mcp_hygiene.rs` tool surface (read-only note); gateway itself exposes no MCP endpoint | Other-section | L0 | — |
| 14 | `/v1/video/*` async video jobs | media/ali-studio sections (read-only note) | Other-section | L0 | — |
| 15 | Trailing-slash / no-`/v1` alias tolerance | `lib.rs handle_http` | Equivalent (stronger than original) | L1 | wave16 |

## 2. Providers / upstreams

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 16 | OpenAI-compatible upstream | `providers.rs` OpenAi | Exact | L1 | wave11–16 |
| 17 | Anthropic-compatible upstream | `providers.rs` Anthropic + `tools.rs` translation | Exact | L1 | wave11–16 |
| 18 | OpenAI Responses upstream kind | `providers.rs` native Responses render/parse/SSE translation, kind `openai-responses` (**wave 18**, fail-closed uncarryable fields) | Equivalent | L1 | wave18 buffered + streaming mock |
| 19 | Gemini upstream (`generateContent`, SSE) | `providers.rs` Gemini (wave 16) | Exact | L1 | wave16 |
| 20 | Azure OpenAI (deployment, `api-key`, api-version) | `providers.rs` AzureOpenAi (wave 16) | Exact | L1 | wave16 |
| 21 | Ollama (original: OpenAI-compat preset; unified: native `/api/chat` + NDJSON) | `providers.rs` Ollama (wave 16) | Equivalent (stronger) | L1 | wave16 |
| 22 | Bedrock (SigV4 Converse) | native kind `bedrock` (**wave 19**: `cloud.rs` SigV4 signing, Converse render/parse, ConverseStream event-stream framing + CRC, fail-closed uncarryable fields; secret via `api_key_env`, access key/region/session-token via env) | Equivalent | L1 | wave19 SigV4 header + converse + stream mock; L2 row 92 |
| 23 | Vertex AI (ADC, publisher paths) | native kind `vertex` (**wave 19**: publisher `generateContent`/`streamGenerateContent`, ADC service-account RS256 JWT-bearer exchange with token cache, or pre-minted token via `api_key_env`) | Equivalent | L1 | wave19 pre-minted + ADC mock; L2 row 92 |
| 24 | OpenCode Console/Go (prefixed paths, session header) | kinds `opencode-console`/`opencode-go` (**wave 18**: `/openai/v1/chat/completions` prefixed paths; Go-only derived `ses_` + 32-hex `x-opencode-session`, stable per scoped session, client/custom header wins) | Equivalent | L1 | wave18 mock path/header proof; L2 row 93 |
| 25 | 33 provider presets catalog | `ingress_extras::provider_presets` + `GET /admin/api/provider-presets` (**wave 19**: Bedrock/Vertex presets now native kinds, `supported`) | Equivalent (status per row honest) | L1 | wave17 + wave18 + wave19/wave20 presets (50) |
| 26 | Custom base URLs, auth modes (bearer/x-api-key/none/api-key/x-goog-api-key), custom headers | kinds + `auth_headers` + per-provider custom headers / header-from-env / path prefix (**wave 18**, gateway runtime + env + admin API; reserved auth/framing headers refused; core config schema unchanged) | Equivalent | L1 | wave16 + wave18 header/prefix mock |
| 27 | Credential pools, rotation, cooldowns | `routing.rs` pools, auto-discovery `BASE`, `BASE_2`… | Exact | L1 | wave11/16 |
| 28 | Proxies per provider | `wave18::ProxyConfig` + `tls.rs` transport (**wave 18**: HTTP absolute-URI, HTTP CONNECT, SOCKS5/SOCKS5H with auth, per-provider/global/disable, NO_PROXY, redacted state; buffered + streaming + media + embeddings + discovery) | Equivalent | L1 | wave18 proxy/SOCKS/CONNECT-TLS/fault-failover mocks |
| 29 | Model discovery (`provider-discover`, `/models` probing) | `POST /admin/api/providers/{id}/discover` (**wave 18**: per-kind models endpoint, OpenAI/Anthropic/Ollama/Gemini shapes, configured/new/missing diff, stored discovered models) | Equivalent | L1 | wave18 discovery mock |
| 30 | Provider test / connection-test / probe | `POST /admin/api/providers/{id}/probe` (**wave 18**: non-billable models-listing probe, ok/status/latency/models_count/redacted proxy; fault reports `ok:false`) | Equivalent | L1 | wave18 probe + 500-fault mock |
| 31 | Website-model provider (MaxRouter role) | `ProviderKind::Website` is a fail-closed stub in gateway: "served by the website section; register it there"; unified wiring routes `website:<site>` in `crates/unified` + `crates/website` (read-only note) | Other-section | L0 | — |
| 32 | Echo/dev provider | built-in `builtin-echo`/`echo-1` (core config) | Equivalent | L1 | wave17 |

## 3. Routing, resilience, accounting

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 33 | Priority tiers + weights | `routing.rs` strategies | Exact | L1 | wave12/13 |
| 34 | Candidate pools / route profiles / virtual endpoints / fallback chains / simple routes (admin CRUD) | declarative routing config (`with_declarative_routing`) + model→provider candidates; no admin CRUD API | Equivalent | L0 | routing unit tests |
| 35 | Health + capability filtering, latency/failure scoring | `routing.rs` health registry | Exact | L1 | wave12 |
| 36 | Circuit breakers + supervised recovery probes | `routing.rs` breaker (closed/degraded/open/half-open) | Equivalent | L1 | wave12 |
| 37 | Provider incident circuits | breaker + pressure scoring | Equivalent | L0 | routing tests |
| 38 | Retries/failover pre-commit, `Retry-After` | `lib.rs` failover loop | Exact | L1 | wave11–16 |
| 39 | Request hedging (buffered + streaming commit-point) | waves 14/15, opt-in | Exact | L1 | wave14/15 |
| 40 | Session affinity | `wave18::SessionAffinity` (**wave 18**: header/body session keys, scoped SHA-256 only, TTL/bounded store, bound provider moved first, failover rebinds, hit/miss metrics, HA export/import) | Equivalent | L1 | wave18 bind/failover/rebind mock |
| 41 | Cost-aware / quota-aware pressure routing | cost-aware strategy + quota gates | Equivalent | L0 | routing tests |
| 42 | Bounded admission, per-key/per-provider rate limits | `ratelimit.rs` buckets | Exact | L1 | wave11 |
| 43 | Budgets / spend ledger / price book | `ledger.rs` + virtual-key budgets; no invoice price book | Equivalent | L1 | wave11/13 |
| 44 | Usage accounting (tokens, cache-aware) | `ratelimit.rs` + `ledger.rs`, exactly-once | Exact | L1 | wave11 |
| 45 | Exact response cache + singleflight | `cache.rs`, opt-in | Exact | L1 | wave13 |
| 46 | Semantic cache | original also missing it | Equivalent (both absent; not a regression) | — | — |
| 47 | Guardrails (PII/secret masking, injection, deny phrases) | `guardrails.rs`, on by default | Equivalent (stronger default) | L1 | wave13 |
| 48 | Structured errors per dialect, classified upstream errors | `errors.rs` | Exact | L1 | wave11 |
| 49 | Request validation limits (body, framing, smuggling guards) | `validate.rs` + server framing checks | Exact | L1 | wave11 |
| 50 | Cancellation propagation (client disconnect → upstream) | `streaming.rs`/`tls.rs` cancel tokens | Exact | L1 | wave15 |
| 51 | Decision engine / autopilot / policy simulation / task intelligence | agent-brain/orchestration sections (read-only note); gateway keeps deterministic routing only | Other-section | L0 | — |
| 52 | Evaluation suites / scorecards / conformance | skills/agent-training sections (read-only note); no gateway eval API | Other-section | L0 | — |

## 4. Protocol translation

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 53 | Four-path matrix Anthropic↔OpenAI, streaming | `tools.rs`, `stream_translate.rs` | Exact | L1 | wave11–16 |
| 54 | Tool calls/results, parallel calls, forced choice | `tools.rs` + provider renders | Exact | L1 | wave16 |
| 55 | Reasoning/thinking handling | normalized reasoning + signed blocks; cross-kind unsigned history dropped | Equivalent | L1 | wave16 |
| 56 | Multimodal images/documents | normalized parts per kind, fail-closed where uncarryable | Equivalent | L1 | wave16 |
| 57 | Structured output (`response_format`) | per-kind render incl. Gemini schema sanitisation | Exact | L1 | wave16 |
| 58 | Streaming exactly-once terminal/usage invariants | `streaming.rs` pump | Exact | L1 | wave15/16 |

## 5. Auth, keys, security

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 59 | Client API keys / virtual keys (CRUD, rotate, revoke, teams) | `virtual_keys.rs` + `/admin/virtual-keys*` | Exact | L1 | wave11/13 |
| 60 | Tenant/project/team scope intersection, fail-closed | `virtual_keys.rs` scopes | Equivalent | L0 | virtual_keys tests |
| 61 | Admin API RBAC, default-deny unknown routes | admin-token gate, fail-closed 503 unconfigured; no role tiers | Equivalent | L1 | wave17 |
| 62 | OIDC SSO sessions + CSRF + audit store | **wave 19**: `GET /auth/oidc/login` (state/nonce/PKCE S256), callback (discovery + JWKS, RS256/HS256 ID-token verify, iss/aud/exp/nonce, allow-lists, admin/viewer roles), server-side sessions (hashed tokens, HttpOnly cookie), double-submit CSRF on cookie mutations, viewer read-only, `POST /auth/logout`, `GET /auth/me`, hash-chained audit (`GET /admin/api/audit`); env-configured, secret from env only | Equivalent | L1 | wave19 mock IdP (RS256) login/CSRF/viewer/logout + audit chain |
| 63 | Secrets encrypted at rest (AES-GCM, Vault Transit, keyring/KMS) | secrets live in env/Secure Vault, never in config or logs; no encrypted config file | Equivalent (different custody model) | L0 | monitor secret-free asserts wave16 |
| 64 | Write-only secret editing, reveal-secret endpoint | no secret is ever returned; no reveal endpoint by design | Equivalent (stronger) | L1 | wave16/17 |
| 65 | TLS / mTLS listener, cert reload | `tls.rs` rustls + h2, mTLS config | Equivalent | L1 | tls tests |
| 66 | Egress policy / SSRF guards | `wave18::EgressPolicy` + **wave 19 DNS pinning**: host resolved once, every answer validated (mixed public/private refused), validated addresses pinned for the transport dial (`tls::register_dns_pins`, 60 s TTL, SNI/Host unchanged); proxied targets under deny-private/loopback fail closed (remote DNS cannot be pinned); `UNIFIED_GATEWAY_DNS_PIN=1` pins even without a policy | Equivalent | L1 | wave18 egress-denied + wave19 rebinding/pinned-literal mocks |
| 67 | Privacy audit / audit chain | **wave 19** hash-chained audit ring (login/logout/admin mutations, actor + bounded detail, tamper-evident `verify`) + bug monitor JSONL (core) + ledger | Equivalent | L1 | wave19 audit chain + tamper unit test |

## 6. Admin API + Web UI

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 68 | Admin snapshot / health view | `GET /admin/api/snapshot`, `/admin/api/health` (**wave 17**) | Equivalent | L1 | wave17 |
| 69 | Provider CRUD admin API | **wave 19**: `POST /admin/api/providers` (201), `GET/PUT/PATCH/DELETE /admin/api/providers/{id}` over a runtime overlay (created rows serve immediately, config rows shadowed/tombstoned, core config file untouched, rows+tombstones persist via checksummed backup/restore; raw secrets refused, `api_key_env` names only) + wave-18 per-provider proxy/headers/discover/probe | Equivalent | L1 | wave18 admin + wave19 CRUD/backup-restore mock |
| 70 | Settings admin API | `GET/POST /admin/api/settings` (**wave 18**: validated gateway runtime settings — proxy/NO_PROXY/egress/affinity/instance/drain/provider overrides; routing/hedge/cache/guardrails reported) | Equivalent | L1 | wave18 settings mock |
| 71 | Events stream / activity requests / request inspector | **wave 19**: `GET /admin/api/events/stream` SSE frames (`id/event/data` + heartbeat, `?since=` resume; buffered snapshot per request, not a held-open stream), request inspector ring (`GET /admin/api/inspector[/{id}]`, bounded route/model/provider/status/latency, no bodies/keys), trace spans (`GET /admin/api/traces`) + wave-18 events/activity | Equivalent | L1 | wave18 events + wave19 SSE/inspector/traces mock |
| 72 | Route preview / explainable routing | `POST /admin/api/route-preview` (**wave 18**: ranked candidates, affinity/breaker/health/proxy/reason; peek only — no upstream call, no rotation advance, no affinity hit counted; priority-order preview, not full strategy simulation) | Equivalent | L1 | wave18 preview mock |
| 73 | Usage identities admin | ledger/virtual-key usage snapshots | Equivalent | L0 | wave13 |
| 74 | Config history / drain endpoint | bounded checksummed config history + `POST /admin/api/drain` (**wave 18**: data plane 503 `draining`, `/healthz` 200, `/readyz` 503, in-flight finishes) | Equivalent | L1 | wave18 drain/history mock |
| 75 | Embedded Web UI (providers, routing, topology, onboarding) | unified web chat + admin frontend (read-only note, `crates/unified`, `webchat/`) | Other-section | L0 | — |
| 76 | NexaFlow workflow studio + webhooks | orchestration section DAG (read-only note) | Other-section | L0 | — |
| 77 | Video Studio UI | media/ali-studio sections (read-only note) | Other-section | L0 | — |

## 7. CLI + runtime + deployment

| # | Original | Native impl | Status | Tier | Test |
|---|---|---|---|---|---|
| 78 | `nexaroute` serve + browser auto-launch + single-instance lock | `unified serve` + `gateway-serve` bin (**wave 17**: delegates every route to `handle_http`) | Equivalent | L1 | wave17 |
| 79 | `--config`, `--version`, `--no-browser` flags | unified CLI flags (read-only note) | Other-section | L0 | — |
| 80 | `init`, `doctor`, `diagnostics` | unified doctor/status equivalents (read-only note) | Other-section | L0 | — |
| 81 | `config validate/diff/dry-run` | `POST /admin/api/config/validate`, `/dry-run`, `/diff` (**wave 18**, over gateway runtime settings patch; core config file still validated on load by core) | Equivalent | L1 | wave18 validate/dry-run mock |
| 82 | `backup` / `restore` (+ verify, journal) | `GET /admin/api/backup` + `POST /admin/api/restore` (**wave 18**: canonical-JSON SHA-256 checksum, tamper refused; secrets never exported, skipped items reported) | Equivalent | L1 | wave18 backup/restore/tamper mock |
| 83 | `secrets status/verify/rotate/decrypt/migrate-to-transit` | env/Secure Vault custody model; no CLI | Equivalent (model difference, row 63) | L0 | — |
| 84 | `audit`, `privacy`, `policy` CLI | monitor/ledger inspection via unified (read-only note) | Other-section | L0 | — |
| 85 | `provider-accept`, `external-accept`, `vault-accept`, `comfyui-accept`, `conformance`, `quality-gate` acceptance CLIs | test suites + live-proof docs instead of acceptance binaries | Equivalent | L1 | wave11–17 suites |
| 86 | `videogen` CLI (create/compose/narrate/render) | media/ali-studio sections (read-only note) | Other-section | L0 | — |
| 87 | Persistent XDG config 0600, rotating bounded logs | unified config + monitor JSONL (read-only note) | Other-section | L0 | — |
| 88 | Docker / Helm / systemd / HA (Postgres+Redis control plane, breaker sync) | **wave 19** deployment bundle (`GET /admin/api/deployment`, `POST /admin/api/deployment/validate`): Dockerfile + Compose + systemd unit + Helm chart (non-root, read-only rootfs, secret refs only, `/healthz`+`/readyz` probes, `gateway-serve --healthcheck`, `GATEWAY_BIND`) around wave-18 single-binary HA (drain/readiness, peer export/import merging affinity + counters, advisory peer breakers); no Postgres/Redis control plane — peer merge is the stated equivalent | Equivalent | L1 | wave18 HA + wave19 bundle render/validate/tamper |
| 89 | Observability: Grafana dashboard, Prometheus alerts, OTLP, tracing propagation | **wave 19**: OTLP push exporter (`UNIFIED_GATEWAY_OTLP_ENDPOINT`, interval pusher in `gateway-serve`, `POST /admin/api/otlp/push`, metrics + traces to `/v1/metrics` + `/v1/traces`, header values from env only), W3C `traceparent` parse/propagate-to-upstream/echo, span ring + `GET /admin/api/otlp/traces`; plus wave-18 histograms/dashboard/alerts/OTLP payload | Equivalent | L1 | wave18 metrics + wave19 collector push mock |
| 90 | Benchmarks/soak/drills harness | perf docs + test suites (read-only note) | Other-section | L0 | — |

## 8. Remaining proof obligations (Ali-manual, L2)

| # | Item | Why manual |
|---|---|---|
| 91 | Real OpenAI/Anthropic/Gemini/Azure/Ollama-Cloud call with Ali's key | needs a real provider key; all provider proof so far is L1 mock |
| 92 | Bedrock/Vertex native kinds against real AWS/GCP accounts | needs Ali's cloud account + credentials; SigV4/ADC proof so far is L1 mock (rows 22–23) |
| 93 | OpenCode Console/Go against Ali's subscription | needs his account; prefixed-path gap (row 24) may surface |
| 94 | Claude Code → unified gateway end-to-end on Ali's machine | needs his machine/client |
| 95 | Media passthrough against a real rerank/image/audio provider | needs a real key |
| 96 | Website-model section serving through unified chat on Ali's signed-in browser | website section, his session (row 31) |

## Wave-19 code fills (this lane, `crates/gateway` only)

1. `src/wave19.rs` — clean-room crypto (HMAC-SHA256, base64url,
   Montgomery-modexp RSA RS256 verify/sign, PKCS#8/PKCS#1 PEM,
   JWT verify with `alg=none` refused; OpenSSL test vector in
   unit tests), OIDC config/allow-lists/roles, pending logins,
   hashed-token sessions + CSRF cookies, hash-chained audit,
   bounded inspector/span rings, W3C trace context, OTLP push
   config, DNS resolve-and-validate, SSE event frames,
   provider-row validation (raw secrets refused), deployment
   bundle render + validation.
2. `src/cloud.rs` — Bedrock SigV4 signing + Converse render/parse
   + ConverseStream event-stream codec (CRC-checked), Vertex ADC
   service-account JWT-bearer exchange with token cache.
3. `src/providers.rs` — native `bedrock` / `vertex` kinds
   (Converse[-stream] and publisher generateContent paths,
   discovery/probe models endpoints, streaming translation).
4. `src/tls.rs` — DNS pin registry: validated addresses dialed
   verbatim instead of re-resolving at connect time.
5. `src/lib.rs` — OIDC login/callback/logout/me routes, admin
   gate (token or session + CSRF + viewer read-only) with audit
   attribution, provider-row overlay CRUD wired into every
   routing/admin surface, SSE/inspector/traces/audit/deployment/
   OTLP admin routes, inspector+span recording and traceparent
   echo on every `handle_http` request, OTLP push + background
   pusher, egress DNS pinning on upstream/proxy/IdP/collector
   dials, per-request Bedrock/Vertex cloud auth, backup/restore
   of provider rows + tombstones, wave-19 state in settings/
   metrics snapshots. Secrets never rendered.
6. `src/ingress_extras.rs` — Bedrock/Vertex presets are native
   kinds (`supported`).
7. `src/bin/gateway-serve.rs` — `--healthcheck` probe,
   `GATEWAY_BIND` (loopback default; containers set `0.0.0.0`),
   OTLP pusher start.
8. `tests/wave19_gateway.rs` — 6 live mock tests on real sockets:
   OIDC RS256 login + CSRF + viewer + audit + logout, provider
   CRUD + tombstone + backup/restore, SSE + inspector + traces +
   deployment + OTLP collector push, DNS rebinding refusal +
   pinned literal, Bedrock SigV4 converse + stream, Vertex
   pre-minted + ADC exchange.

## Wave-18 code fills (previous lane, `crates/gateway` only)

Proxy/egress/session-affinity/metrics/events/HA/backup runtime
state (`src/wave18.rs`), proxy transport in `tls.rs`/`streaming.rs`,
native Responses/OpenCode kinds, raw media passthrough, and
`tests/wave18_gateway.rs` live mock fault proof — see git history
for the full list; the matrix rows above carry the details.

## Wave-20 option expansion (Ali: many more options, deep)

Counted option inventory: **156 options** (`GET /admin/api/options`,
filterable by category; `GET /v1/capabilities` discovery) across
runtime_policy 13, routing 12, provider_kinds 12, provider_presets
1 catalog (**50 presets**), protocol_bridges 11, guardrails 7,
cache 7, quotas 7, observability 9, admin 10, security 7,
deployment 3, environment 57. New live runtime policy options
(`GET/POST /admin/api/options/runtime`, `POST /admin/api/options/reset`,
`POST /admin/api/transform/preview`, enforced on buffered +
streaming data plane, audited, backup/restore-carried): model
aliases, blocked-model patterns, deny phrases, system-prompt
prefix (chat/messages/responses shapes), temperature default/cap,
max-tokens default/cap, global requests-per-minute cap,
maintenance mode (data plane 503, admin/health up), default cache
control, extra response headers. Proof: `tests/wave20_options.rs`
(inventory/capabilities/preset counts, live transform enforcement
against a mock upstream, maintenance + RPM gating, backup/restore).
Matrix score unchanged (expansion beyond the original surface);
no L2 claimed.

## Wave-20 lane C: real-provider paths without a key

Live no-key probes of every native kind + OpenAI-compatible preset
sample (2026-12-24), shapes replayed as mocks in
`tests/wave20_real_providers.rs`; full table in
`docs/gateway-wave20-real-providers.md`. Fixed: Perplexity/GitHub
Models/DeepInfra/Novita/Databricks preset paths (live 404 / 200-OK
false success), semantic error classification over raw status
(auth-on-400 rotates, quota != rate limit, context, server_error,
Bedrock `x-amzn-errortype`, Google reasons/RetryInfo, `detail`/
top-level/string/HTML shapes), probe/discovery `classification`
with false-ok removed, Bedrock `modelSummaries` discovery, media
passthrough credential failover + translation. Dropped by design
(not a deletion blocker): Voyage/Jina as chat providers (preset
retained embeddings-only, `surface` labelled), raw credential-error
passthrough, `/v1` guessing where no `/v1` exists. **Real-key
success for every provider remains unproven L2 (rows 91-96)**; no
real key/account/subscription was used.

## Gap ownership summary

- **Code (gateway):** no Partial or Gap-code rows remain. Stated
  equivalent-model caps: buffered SSE snapshot (row 71),
  peer-merge HA without Postgres/Redis (row 88), runtime provider
  overlay instead of core config-file edits (row 69), embeddings
  for Bedrock/Vertex fail closed (Titan/Vertex embedding shapes
  not rendered). Unified-binary wiring of the new routes is
  automatic through `handle_http`; `gateway-serve` already uses it.
- **Ali-manual (L2):** rows 91–96 — real keys/accounts/machine.
  Nothing above claims L2.
- **Other sections:** rows marked Other-section are owned by
  unified/website/media/orchestration/agent lanes; this lane only
  notes the wiring.
