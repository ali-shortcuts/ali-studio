# Inventory — NexaRoute (original) → Ali Studio unified (NEW)

Wave 18b exhaustive inventory. Original:
`~/workspace/projects/repo-unification-review/nexaroute` (Go, v0.24.0
line, HEAD `18d19de`, 2,188 files excl. `.git`/`node_modules`/`target`;
binaries `cmd/gateway` + `cmd/videogen`, 41 `internal/*` packages,
embedded web UI). NEW: this repo (`crates/gateway` = `unified-gateway`,
plus `crates/unified`, `crates/website`, `crates/media`,
`crates/ali-studio`, `crates/orchestration`, `crates/agent-brain`,
`crates/skills`, `crates/core`, `webchat/`).

Method: every CLI dispatch case, every `mux.Handle/HandleFunc` pattern
(76), every provider preset (33) and adapter type, every internal
package, env var, UI page, deploy/script/workflow surface was extracted
from original source (non-test `.go`) and mapped below. This file is the
deletion checklist companion to `docs/traceability-gateway.md` (90
feature rows + 6 Ali-manual L2 rows, cited as `T#n`); where the two
disagree, traceability's proof tier governs.

Status legend (same as traceability): `Exact` same surface/semantics ·
`Equivalent` summarized/stronger compatible equivalent (Ali wave-17
rule) · `Partial` bounded subset, cap named · `Other-section` owned by
another unified crate · `Gap-manual` needs Ali key/account/machine.
Tiers: `L0` unit/fixture, `L1` local live mock/sockets, `L2` real
external. **No row claims L2.**

## Verdict summary

| Surface | Original count | Mapped Exact/Equivalent/Other | Partial | Unmapped code gap |
|---|---|---|---|---|
| CLI commands (27 gateway leaf subcommands + serve + 8 videogen) | 36 | 36 | 0 | 0 |
| HTTP mux route patterns | 76 | 67 | 9 | 0 |
| Provider presets | 33 | 33 (2 capped) | 0 | 0 |
| Provider adapter types | 10 | 10 (2 capped) | 0 | 0 |
| Internal packages / feature areas | 41 | 38 | 3 | 0 |
| Web UI pages | 15 | 15 (other-section) | 0 | 0 |
| Env vars | 25 | 25 (custody model differs) | 0 | 0 |

Traceability score stands: **86/90 mapped (95.6%), Partial 4
(T62, T69, T71, T88), Gap-code 0, L1-proven 63/90, L2 0/6.**
Deletion is therefore **not yet unconditional** — see checklist §10.

## 1. CLI — `nexaroute` (cmd/gateway)

Serve mode (no subcommand): flags `--config PATH` (default XDG
`~/.config/nexaroute/config.json`, 0600), `--no-browser`, `--version`;
single-instance lock, browser auto-launch, rotating bounded logs,
async provider probing. NEW: `unified serve` + `gateway-serve` bin
(`crates/gateway/src/bin/gateway-serve.rs`, delegates to
`handle_http`/`handle_http_raw`), unified CLI flags. Equivalent, L1 (T78–T80, T87).

| # | Original command | NEW mapping | Status |
|---|---|---|---|
| C1 | `init` | unified `init` / first-run config (other-section) | Equivalent |
| C2 | `doctor` | unified `doctor`/`status` | Equivalent |
| C3 | `diagnostics bundle --config --output [--bundle] [--max-age] [--no-log-errors] [--overwrite]` | unified doctor/status + monitor JSONL export; no identical bundle format | Equivalent |
| C4 | `config validate\|diff\|dry-run [--config]` | `POST /admin/api/config/validate\|/diff\|/dry-run` (gateway runtime settings; core config validated on load) | Equivalent L1 (T81) |
| C5 | `backup` | `GET /admin/api/backup` (canonical-JSON SHA-256, secrets never exported) | Equivalent L1 (T82) |
| C6 | `restore` (+ verify/journal, `restore_verify.go`) | `POST /admin/api/restore`, tamper refused, skipped items reported | Equivalent L1 (T82) |
| C7 | `secrets status` | env/Secure-Vault custody; no CLI surface | Equivalent (model diff, T63/T83) |
| C8 | `secrets verify` | same | Equivalent |
| C9 | `secrets rotate` | same (rotate in vault/env) | Equivalent |
| C10 | `secrets decrypt` | deliberately absent — no secret ever returned | Equivalent (stronger, T64) |
| C11 | `secrets migrate-to-transit` | absent — no Vault Transit custody | Equivalent (model diff) |
| C12 | `secrets rewrap-transit` | absent — same | Equivalent (model diff) |
| C13 | `audit verify [--config] [--format text\|json]` | monitor JSONL + ledger inspection via unified; no hash chain | Equivalent (T67/T84) |
| C14 | `privacy audit [--config] [--format text\|json]` | guardrails + secret-free monitor asserts; unified `privacy` | Equivalent |
| C15 | `policy simulate --config --policy --fixtures [--format]` | agent-brain/orchestration policy surface (other-section); gateway route-preview | Equivalent |
| C16 | `policy replay` | other-section (orchestration) | Equivalent |
| C17 | `policy promote` | other-section | Equivalent |
| C18 | `policy rollback` | other-section + config history | Equivalent |
| C19 | `provider-accept` | gateway test suites wave11–18 + live-proof docs, no acceptance binary | Equivalent L1 (T85) |
| C20 | `external-accept` (loopback/provider/oidc modes) | test suites; OIDC live part = Gap-manual | Equivalent / Gap-manual |
| C21 | `vault-accept` | custody-model difference; no Vault to accept | Equivalent |
| C22 | `comfyui-accept` | media/ali-studio section proof (other-section) | Equivalent |
| C23 | `conformance [canary]` | conformance fixtures in gateway suites wave11–17 | Equivalent L1 |
| C24 | `quality-gate compare\|summarize` | skills/agent-training eval surface (other-section) | Equivalent |
| C25 | `nexaflow` wiring (`nexaflow.go`, not a dispatch case; runs inside serve) | orchestration DAG (other-section) | Equivalent (T76) |
| C26 | `desktop` (`desktop.go`, tray/launch integration inside serve) | unified binary launch (other-section) | Equivalent |
| C27 | `controlplane_runtime` (file/memory/postgres/redis, inside serve) | single-binary HA state export/import; no Postgres/Redis | **Partial (T88)** |

## 2. CLI — `videogen` (cmd/videogen)

Flags: `--base-url` (`NEXAROUTE_URL`, default `http://127.0.0.1:8080`),
`--token-env` (`NEXAROUTE_VIDEO_TOKEN`), `--file`, `--text-file`,
`--model` (Piper ONNX), `--piper-bin`, `--id`, `--asset-id`, `--out`,
`--dry-run`. All eight commands map to media/ali-studio sections
(other-section, T14/T77/T86); real render proof is Ali-manual.

| # | Command | NEW mapping | Status |
|---|---|---|---|
| V1 | `videogen providers` | media section provider list | Other-section |
| V2 | `videogen create` (VideoRequest JSON) | media/ali-studio video jobs | Other-section |
| V3 | `videogen job-get --id` | media job status | Other-section |
| V4 | `videogen job-cancel --id` | media job cancel | Other-section |
| V5 | `videogen asset-download --id --asset-id --out` | media asset export | Other-section |
| V6 | `videogen compose` (EpisodeSpec JSON) | ali-studio compose pipeline | Other-section |
| V7 | `videogen narrate --text-file --model --piper-bin --out` | media narration/TTS (natural Persian speech unproven) | Other-section |
| V8 | `videogen render` | ali-studio render pipeline | Other-section |

## 3. HTTP routes — data plane & meta (76 mux patterns total)

| Route | NEW mapping | Status |
|---|---|---|
| `POST /v1/chat/completions` | gateway `lib.rs handle_http` | Exact L1 (T1) |
| `POST /v1/messages` | gateway anthropic ingress | Exact L1 (T2) |
| `POST /v1/responses` | `responses.rs` (hosted tools/background fail closed) | Equivalent L1 (T3) |
| `POST /v1/messages/count_tokens` | local labelled estimate (original: upstream first) | Equivalent L1 (T4) |
| `GET /v1/models`, `GET /v1/models/{id}` (subpath of `/v1/models`) | `models_visible`/`model_retrieve`, virtual-key filtered | Exact L1 (T5–T6) |
| `POST /v1/embeddings` | `embeddings.rs` multi-kind | Exact L1 (T7) |
| `GET /v1beta/models`, `POST /v1beta/models/{m}:generateContent`, `:streamGenerateContent` | `ingress_extras.rs` + `gemini_generate` (buffered SSE) | Equivalent L1 (T8) |
| `POST /v1/rerank` | `media_passthrough_raw` JSON/multipart/binary, failover | Equivalent L1 (T9) |
| `POST /v1/images/generations` (+ NEW-only `/edits`, `/variations`) | media passthrough raw | Equivalent L1 |
| `POST /v1/audio/speech`, `POST /v1/audio/transcriptions` (+ NEW-only `/translations`) | media passthrough raw | Equivalent L1 |
| `POST /v1/moderations`, `POST /v1/completions` (NEW-only, original via media) | media passthrough raw | Equivalent L1 |
| `/v1/video/` subtree: `POST/GET /v1/video/jobs`, `GET /v1/video/jobs/{id}`, `GET …/assets/{asset}`, `GET /v1/video/providers`, `POST /v1/video/universal/plan` | media/ali-studio sections | Other-section (T14) |
| `GET /healthz`, `GET /readyz` | gateway `handle_http` (drain-aware) | Exact L1 (T10) |
| `GET /metrics` | wave17 series + `wave18::MetricsRegistry` histograms | Equivalent L1 (T11) |
| `GET /version`, `GET /api/hello` | unified binary status routes | Other-section (T12) |
| `/mcp` (MCP gateway, upstream tool proxy) | unified `mcp_hygiene.rs` tool surface; gateway exposes no MCP endpoint | Other-section (T13) |
| `GET /` (embedded Web UI) | unified web chat + admin frontend (`webchat/`, `crates/unified`) | Other-section (T75) |
| `/nexaflow/webhooks/` (trigger webhooks) | orchestration section webhooks | Other-section (T76) |
| Trailing-slash / no-`/v1` alias tolerance | gateway `handle_http` (stronger) | Equivalent L1 (T15) |

## 4. HTTP routes — admin API & auth

Original authz: server-side RBAC permission per route, unknown routes
denied. NEW: admin-token gate, fail-closed 503 unconfigured, no role
tiers (Equivalent, T61) — except OIDC rows below.

| Route (original) | NEW mapping | Status |
|---|---|---|
| `GET /admin/api/snapshot` | `GET /admin/api/snapshot` | Equivalent L1 (T68) |
| `GET /admin/api/health` (NEW name for health view) | `GET /admin/api/health` | Equivalent L1 |
| `GET /admin/api/csrf-token` | no cookie session → no CSRF token pair | **Partial (T62)** |
| `GET /admin/auth/login`, `GET /admin/auth/oidc/callback`, `GET /admin/auth/status`, `POST /admin/auth/logout` | unified admin token + pairing; no OIDC SSO/CSRF/audit store | **Partial (T62)** |
| `GET /admin/api/audit` | event ring `GET /admin/api/events?since=&limit=` + monitor JSONL; no hash chain | Equivalent (T67) |
| `GET /admin/api/security-snapshot` | backup export (checksummed); no live security-store snapshot | Equivalent |
| `GET /admin/api/events/stream` (SSE) | bounded ring `GET /admin/api/events` poll; **no SSE stream** | **Partial (T71)** |
| `GET /admin/api/activity/requests?limit=&window=` | `GET /admin/api/activity`; no per-request inspector detail | **Partial (T71)** |
| `GET /admin/api/providers`, `GET /admin/api/providers/{id}` | `GET /admin/api/providers` + per-provider subroutes | Equivalent L1 (T69) |
| `POST /admin/api/providers`, `PUT/DELETE /admin/api/providers/{id}` | core config-file owned; **no create/delete in gateway** | **Partial (T69)** |
| `POST /admin/api/providers/{id}/reveal-secret` | deliberately absent; secrets never returned | Equivalent (stronger, T64) |
| `GET /admin/api/provider-presets?q=&category=` | `GET /admin/api/provider-presets` (33 presets) | Equivalent L1 (T25) |
| `POST /admin/api/provider-check` | probe/discover validation path | Equivalent L1 (T30) |
| `POST /admin/api/provider-test` | `POST /admin/api/providers/{id}/probe` (non-billable) | Equivalent L1 |
| `POST /admin/api/connection-test` | probe (ok/status/latency/models_count) | Equivalent L1 |
| `POST /admin/api/provider-discover` | `POST /admin/api/providers/{id}/discover` (diff + stored) | Equivalent L1 (T29) |
| `POST /admin/api/probe` (run probes now) | per-provider probe | Equivalent L1 |
| `GET /admin/api/compat`, `POST /admin/api/compat/reset` | provider-kind capability reporting in presets/snapshot; no compat matrix endpoint | Equivalent |
| `GET/PUT /admin/api/settings` | `GET/POST /admin/api/settings` (validated runtime settings) | Equivalent L1 (T70) |
| `GET/POST /admin/api/client-keys`, `DELETE /admin/api/client-keys/{id}`, `POST …/{id}/rotate` | `virtual_keys.rs` + `/admin/virtual-keys`, `/rotate`, `/revoke`, `/teams` | Exact L1 (T59–T60) |
| `GET /admin/api/usage/identities` | `GET /admin/api/usage-identities` + ledger snapshots | Equivalent (T73) |
| `GET/POST /admin/api/config/history` | bounded checksummed history + `GET /admin/api/config-history` | Equivalent L1 (T74) |
| `GET/POST /admin/api/drain` | `POST /admin/api/drain` (data 503, healthz 200, readyz 503) | Equivalent L1 (T74) |
| `POST /admin/api/route-preview` | `POST /admin/api/route-preview` (peek-only ranked candidates) | Equivalent L1 (T72) |
| `GET/POST /admin/api/autopilot` | agent-brain/orchestration (other-section); gateway deterministic routing only | Other-section (T51) |
| `GET/POST /admin/api/virtual-endpoints`, `GET/PUT/DELETE …/{id}` | declarative routing config + model→provider candidates; no admin CRUD | Equivalent L0 (T34) |
| `GET/POST /admin/api/route-profiles`, `…/{id}` CRUD | same declarative routing | Equivalent L0 |
| `GET/POST /admin/api/candidate-pools`, `…/{id}` CRUD | same | Equivalent L0 |
| `POST /admin/api/simple-routes`, `PUT/DELETE …/{id}` | same | Equivalent L0 |
| `GET/POST /admin/api/fallback-chains`, `…/{id}` CRUD | fallback chains in routing strategies | Equivalent L0 |
| `GET /admin/api/scorecards`, `GET …/{deployment}` | skills/agent-training (other-section) | Other-section (T52) |
| `GET /admin/api/evaluation/suites`, `GET …/runs`, `POST …/run` | skills/agent-training eval (other-section) | Other-section (T52) |
| `GET/POST /admin/api/endpoint` (compat endpoint + credential rotate) | virtual-key rotate + client base-URL config | Equivalent |
| `POST /admin/api/video/jobs/{id}/force-fail` | media section job control | Other-section |
| NexaFlow: `GET /admin/api/nexaflow/nodes`, `GET …/templates`, `GET …/templates/{id}`, `POST …/templates/{id}/instantiate`, `GET/POST …/definitions`, `POST …/definitions/validate`, `…/definitions/{id}/validate\|publish\|versions\|runs`, `GET …/runs`, `GET …/runs/{id}`, `POST …/runs/{id}/resume\|approve\|cancel`, `GET …/audit` | orchestration DAG + templates (other-section) | Other-section (T76) |
| NEW-only admin: `/admin/api/backup`, `/restore`, `/config/validate\|dry-run\|diff`, `/ha`, `/ha/export`, `/ha/import`, `/grafana-dashboard`, `/prometheus-alerts`, `/otlp/metrics`, `/metrics.json` | wave18 additions, no original counterpart needed | Equivalent+ (T82/T88/T89) |

OpenAPI contract `docs/api/admin-openapi.yaml` (~45 documented paths):
superseded by the route tables above; NEW has no published OpenAPI
file — documentation gap only, not a capability gap.

## 5. Providers — adapter types & presets

Adapter types (original `Type` → NEW `ProviderKind` in
`crates/gateway/src/providers.rs`):

| Original type | NEW kind | Status |
|---|---|---|
| `openai_compatible` | OpenAi | Exact L1 (T16) |
| `anthropic_compatible` | Anthropic + `tools.rs` translation | Exact L1 (T17) |
| `openai_responses` | `openai-responses` native render/parse/SSE | Equivalent L1 (T18) |
| `gemini` | Gemini `generateContent` + SSE | Exact L1 (T19) |
| `azure_openai` | AzureOpenAi (deployment, `api-key`, api-version) | Exact L1 (T20) |
| (Ollama via openai_compatible preset) | Ollama native `/api/chat` + NDJSON | Equivalent, stronger (T21) |
| `bedrock` (SigV4 Converse, `sigv4.go`) | preset → Bedrock OpenAI-compatible endpoint as `openai`; **no SigV4/Converse** | Equivalent, capped L0 (T22) |
| `vertex` (ADC, publisher paths) | preset → Vertex OpenAI-compatible endpoint as `openai`; **no ADC refresh** | Equivalent, capped L0 (T23) |
| `opencode-console` | `opencode-console` prefixed paths | Equivalent L1 (T24) |
| `opencode-go` | `opencode-go` + derived `ses_` session header | Equivalent L1 (T24) |
| `opencode-zen` (+ `-chat`/`-messages`/`-responses` profiles) | profiles covered by console/go + openai/anthropic/responses kinds | Equivalent |
| website-model (MaxRouter role, not in original) | `ProviderKind::Website` fail-closed stub; `crates/website` serves it | Other-section (T31) |
| echo/dev | built-in `builtin-echo`/`echo-1` | Equivalent L1 (T32) |

Auth modes `bearer` / `x-api-key` / `none` / `api-key` /
`x-goog-api-key`, custom base URLs/headers/header-from-env/path
prefix, credential pools + rotation + cooldowns, per-provider proxies
(HTTP absolute-URI, CONNECT, SOCKS5/5H, NO_PROXY), concurrency limits:
all Equivalent L1 (T26–T28).

All 33 presets (`internal/providers/presets.go` →
`ingress_extras::provider_presets`, served at
`GET /admin/api/provider-presets`, each with honest per-row status):

`custom`, `anthropic`, `openai`, `openai-responses`, `amazon-bedrock`
(capped, T22), `azure-openai`, `google-vertex` (capped, T23),
`google-gemini`, `openrouter`, `deepseek`, `groq`, `together`,
`mistral`, `xai`, `fireworks`, `cerebras`, `nvidia-nim`, `sambanova`,
`siliconflow`, `siliconflow-cn`, `moonshot`, `minimax`, `qwen-intl`,
`qwen-us`, `perplexity`, `huggingface`, `github-models`, `chat2api`,
`ollama`, `lmstudio`, `vllm`, `opencode-console`, `opencode-go`.
Categories (Custom/Direct/Cloud/Gateway/Fast inference/Inference/
Search/Local bridge/Local) and search/category filtering preserved.
Status: Equivalent L1 (T25); real-account proof Gap-manual (T91–T93).

## 6. Feature areas — 41 internal packages

| Original package(s) | Feature | NEW home | Status |
|---|---|---|---|
| `router`, `route` | priority tiers, weights, candidate pools, fallback, provider-diverse ordering | `routing.rs` strategies | Exact/Equivalent (T33–T34) |
| `health`, `probe` | health + capability filtering, latency/failure scoring, classified probe failures, async probing | `routing.rs` health registry + probe endpoint | Exact L1 (T30/T35) |
| `breakersync`, `sharedstate` | circuit breakers, supervised recovery (5 probes, 3-of-5, 15-min cooldown), incident circuits, cross-node breaker sync | breaker closed/degraded/open/half-open + HA peer advisory breakers | Equivalent L1 (T36–T37/T88) |
| `transport`, `egress` | retries/failover pre-commit, `Retry-After`, hedging, cancellation, SSRF/egress policy, proxies | `lib.rs` failover, waves14/15 hedging, `wave18::EgressPolicy`, `tls.rs` proxy transport | Exact/Equivalent L1 (T28/T38–T39/T50/T66); DNS not resolver-pinned |
| `router` (affinity) | session affinity | `wave18::SessionAffinity` (hashed, TTL, rebind) | Equivalent L1 (T40) |
| `budget`, `pricing`, `usage` | budgets, spend ledger, price book, cost/quota-aware pressure, usage accounting (cache-aware, exactly-once) | `ledger.rs` + `ratelimit.rs`; no invoice price book | Equivalent L1 (T41/T43–T44) |
| `cache` | exact response cache + singleflight; semantic cache (absent in original too) | `cache.rs` opt-in | Exact L1 (T45–T46) |
| `guardrail`, `privacyaudit` | PII/secret masking, injection, deny phrases, privacy audit | `guardrails.rs` on by default | Equivalent, stronger (T47) |
| `protocol`, `translate`, `compat` | four-path Anthropic↔OpenAI matrix, tools, reasoning, multimodal, structured output, streaming invariants, compat engine | `tools.rs`, `stream_translate.rs`, `streaming.rs`, per-kind renders | Exact L1 (T53–T58) |
| `core`, `feature` | structured dialect errors, classified upstream errors, validation limits, smuggling guards | `errors.rs`, `validate.rs` | Exact L1 (T48–T49) |
| `virtualkeys`, `authz` | client/virtual keys CRUD/rotate/revoke/teams, tenant/project/team scopes, admin RBAC default-deny | `virtual_keys.rs`, admin-token gate (no role tiers) | Exact/Equivalent (T59–T61) |
| `securitystore`, `secrets` | OIDC SSO + CSRF + audit store; AES-GCM at rest, Vault Transit, keyring/KMS, write-only secrets, reveal endpoint | env/Secure-Vault custody, never returned, no reveal; **no OIDC** | **Partial (T62)** + Equivalent (T63–T64) |
| `config` | XDG config 0600, hot reload, history, drain, strict config | core config + gateway runtime settings/history/drain | Equivalent L1 (T70/T74/T87) |
| `controlplane` (13 files) | Postgres/Redis HA control plane, leader/state sync | single-binary HA export/import merge; **no Postgres/Redis/Docker/Helm/systemd in gateway** | **Partial (T88)** |
| `decision` (26), `autopilot`, `policysim`, `taskintel`, `taskprofile` | decision engine/chains/policies, autopilot, policy simulation, task intelligence/profiles, coding profiles | agent-brain/orchestration (other-section) | Other-section (T51) |
| `eval`, `evallive`, `scorecards`, `qualitygate` | evaluation suites/runs, live eval, scorecards, quality gate | skills/agent-training (other-section) | Other-section (T52) |
| `nexaflow` (36) | workflow studio: nodes, templates, definitions, runs, approve/resume/cancel, webhooks, audit | orchestration DAG (other-section) | Other-section (T76) |
| `video` (39) | async video jobs, providers, universal plan, compose/narrate/render, ComfyUI, Piper | media/ali-studio (other-section) | Other-section (T14/T77/T86) |
| `events`, `telemetry`, `logging` | event stream/feed, Prometheus, OTLP, tracing propagation, Grafana/alerts, rotating logs | metrics registry + dashboard/alerts/OTLP payload endpoints; no OTLP push, no tracing propagation | Equivalent L1, capped (T11/T71/T89) |
| `desktop` | desktop launch/tray integration | unified binary (other-section) | Equivalent |
| `httpapi` (62) + `web/` | all routes above + embedded UI (§7) | gateway + unified frontend | see §3–§4, §7 |
| `providers` (14) | adapters, presets, profiles, discovery, conformance manifest, SigV4 | `providers.rs`, `ingress_extras.rs` | see §5 |
| `retrysafety` | retry-safety classification | failover loop pre-commit rules | Exact (T38) |
| `doccheck` | docs consistency checks | docs/traceability discipline (this file) | Equivalent |

## 7. Web UI — 15 pages (`internal/httpapi/web/index.html` + studio)

`overview`, `providers`, `models`, `routing`, `activity`, `access`,
`audit`, `cost`, `evals`, `observability`, `playground`, `policies`,
`settings`, `video`, `workflows` — plus `studio.html` (NexaFlow/Video
studio), `visual-agent.js`, fa/en i18n + RTL, dark/light, responsive
desktop/tablet/phone. NEW: unified web chat + admin frontend
(`webchat/`, `crates/unified`), media/orchestration sections for
video/workflows. Status: Other-section (T75/T77); page-for-page UI
parity is not claimed — capability parity via §3–§6 surfaces.

## 8. Config & environment

Config top-level keys (`configs/config.example.json`): `listen`,
`client_base_url`, `control_plane`, `admin`, `routing`, `probe`,
`decision`, `decision_chains`, `decision_provider_health`,
`decision_policies`, `providers`, `logging`, `cache`, `client_auth`,
`evaluation`, `decision_providers`; video config `video`
(`configs/video.example.json`). NEW: core config (providers/routing/
keys) + gateway runtime settings (proxy/NO_PROXY/egress/affinity/
instance/drain/overrides) + other-section configs for
decision/eval/video. Equivalent; no byte-compatible config import —
migration is re-entry via admin API/config, secrets re-entered from
vault (never exported).

Env vars (25): `NEXAROUTE_LISTEN`, `NEXAROUTE_CONFIG`,
`NEXAROUTE_CLIENT_BASE_URL`, `NEXAROUTE_ADMIN_KEY`,
`NEXAROUTE_ADMIN_BIND_LOCAL_ONLY`, `NEXAROUTE_STRICT_CONFIG`,
`NEXAROUTE_LOG_FILE`, `NEXAROUTE_URL`, `NEXAROUTE_VIDEO_TOKEN`,
`NEXAROUTE_VIDEO_FONT`, `NEXAROUTE_FFMPEG` → unified/gateway/media
equivalents. Custody vars `NEXAROUTE_MASTER_KEY[_FILE]`,
`NEXAROUTE_LEGACY_MASTER_KEY[_FILE]`, `NEXAROUTE_KEY_PROVIDER[_COMMAND|_ENV|_REF]`,
`NEXAROUTE_TRANSIT_ENABLED|_KEY|_MOUNT` → deliberately absent
(env/Secure-Vault model, T63). Canary vars `NEXAROUTE_CANARY_API_KEY`,
`_SECRET_KEY`, `_SESSION_TOKEN` → test-suite fixtures. Status:
Equivalent (model difference named).

Client onboarding preserved: Claude Code (`ANTHROPIC_BASE_URL` →
gateway, `ANTHROPIC_MODEL` alias e.g. `coding`/`claude-auto`, client
credentials never forwarded upstream), OpenCode/Codex/Gemini-CLI
ingress shapes via §3 routes. End-to-end on Ali's machine: Gap-manual
(T94).

## 9. Deployment, scripts, CI, docs

| Original surface | NEW mapping | Status |
|---|---|---|
| `Dockerfile`, `deploy/helm/nexaroute` (chart, values, templates), `deploy/ha` (Postgres/Redis StatefulSets), `deploy/killercoda`, `deploy/systemd` (user+system units), `deploy/observability` (Grafana JSON, Prometheus alerts) | single binary; Grafana/alerts as admin endpoints; **no Docker/Helm/systemd/Postgres/Redis packaging in gateway crate** | **Partial (T88–T89)** |
| `scripts/install.sh` (Linux amd64/arm64, SHA256, atomic gateway+videogen install), `install-systemd-user.sh`, `build-release.sh`, `verify*.sh`, `write-checksums.sh`, `generate-sbom.sh` | unified release packaging (other-section) | Equivalent |
| Bench/soak/stress/load scripts + `benchmarks/` baselines, drills, SLO | perf docs + test suites (other-section) | Other-section (T90) |
| Acceptance scripts (HA two-host, k8s, OIDC, Vault, browser-evidence, a11y, flake-hunt, coverage/quality gates) | wave11–18 suites + live-proof docs; live IdP/Vault/k8s acceptance not reproduced | Equivalent / Gap-manual |
| 21 GitHub workflows (ci, release, security, audit, quality-gate, soak, conformance-live-canary, provider/oidc/vault/ha/k8s acceptance, redis integration, browser-evidence, coverage, flake-hunt, independent-environment, opencode) | unified repo CI (other-section); live-canary equivalents need real keys | Equivalent / Gap-manual |
| ~50 docs (`docs/*.md`, ADRs 0001–0010, capability/contract/provider matrices, runbooks) + `README.md`, `ARCHITECTURE.md`, `SECURITY.md`, `AGENTS.md`, `GEMINI.md` | `docs/traceability-gateway.md`, `docs/gateway-wave*.md`, this inventory, unified README | Equivalent (knowledge preserved in NEW docs; originals die with repo) |
| `Makefile`, `.golangci.yml`, `go.mod` toolchain | Cargo workspace | Equivalent |

## 10. Deletion checklist — NexaRoute original repo

Do **not** delete until every box is checked or Ali explicitly waives
it in writing. Current state: 4 Partial rows + 6 manual L2 rows open.

### Blockers (capability)
- [ ] T62 OIDC SSO + CSRF + audit store: implement in unified, or Ali
      waives (admin-token + pairing accepted as replacement).
- [ ] T69 core provider-row create/delete via admin API: expose from
      core, or Ali waives (config-file-owned providers accepted).
- [ ] T71 SSE events stream + per-request inspector detail: implement,
      or Ali waives (poll ring + activity accepted).
- [ ] T88 deployment packaging: Docker/Helm/systemd/Postgres/Redis
      around HA state, or Ali waives (single-binary HA accepted).
- [ ] Caps inside Equivalent rows accepted or closed: Bedrock SigV4
      (T22), Vertex ADC (T23), OTLP push + tracing propagation (T89),
      egress DNS resolver pinning (T66), declarative-routing admin
      CRUD absence (T34), invoice price book absence (T43), hash-chain
      audit absence (T67), admin RBAC role tiers absence (T61),
      OpenAPI file absence (§4), config byte-import absence (§8).

### Blockers (proof, Ali-manual L2 — T91–T96)
- [ ] T91 real OpenAI/Anthropic/Gemini/Azure/Ollama-Cloud call with
      Ali's key through NEW gateway.
- [ ] T92 Bedrock/Vertex compatible-endpoint presets vs real AWS/GCP.
- [ ] T93 OpenCode Console/Go vs Ali's subscription.
- [ ] T94 Claude Code → NEW gateway end-to-end on Ali's machine.
- [ ] T95 media passthrough vs real rerank/image/audio provider.
- [ ] T96 website-model section through unified chat, signed-in browser.
- [ ] Real Windows/Chrome/network + real install/uninstall of the
      unified binary (standing unproven item, unified-rust topic).

### Pre-delete steps
- [ ] Freeze original: tag final state, export config backup
      (`GET /admin/api/backup` equivalent data: providers, routes,
      virtual keys metadata — secrets re-entered from vault, never
      exported), record preset/route inventory = this file.
- [ ] Confirm no live deployment still points clients (Claude Code,
      OpenCode, systemd unit, Docker/Helm) at the Go binary.
- [ ] Confirm NEW release containing gateway wave18 is published and
      CI-green at exact head; `cargo test -p unified-gateway` green.
- [ ] Archive-or-delete decision by Ali (repo `ali-shortcuts/nexaroute`
      + local `repo-unification-review/nexaroute` clone); deletion is
      Ali's explicit call, per standing rule — this inventory only
      evidences readiness.
- [ ] After deletion: remove NexaRoute references from unified docs
      index, keep this inventory + traceability as the record.

**Readiness today: NOT READY for unconditional deletion** — mapped
86/90 (95.6%) with 4 Partial + 6 manual L2 rows open; ready the moment
Ali waives or the lanes close the boxes above.
