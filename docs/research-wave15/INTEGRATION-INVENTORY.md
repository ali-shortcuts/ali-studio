# Integration inventory — wave 15, lane L

Date: 2026-12-22, snapshot 11:44 UTC. Local only, v0.1, no
GitHub/push, no code or packages changed in this lane. Every
connectable tool/integration found in the tree, classified
**native** (own Rust/JS in this repo), **engine** (external binary,
site, service or weights doing the work, labelled), **missing**
(no code evidence; grep-verified where stated), or **in-flight**
(wave-15 lane code present in tree at snapshot, not yet evidenced
or integrated — counted nowhere). Licence notes are engineering
summaries from the repo's own licence maps, not legal advice;
re-check before any public release.

Live tiers (wave-14 definitions): L0 unit/mock/fixture, L1 real
local environment (real binary/files/engine/loopback), L2 real
external environment (signed-in site, real Telegram bot, real
provider key, real Windows, Ali's machine/network).

Snapshot counts (`tests-live/wave12-counts.sh`, grep only, no
build; the tree was moving under parallel wave-15 lanes, so
re-run at integration): non-vendored Rust 199,723 lines /
1,471 `#[test]` attributes, ali-studio vendored apart
(216,560 / 2,438), scanner 86 catalogued checks, media 179
tools, CLI registry 34 commands, monitor 59 capabilities /
36 faults. Lines/tests are depth, never capability ratios.

## Summary

| Domain | Native | Engine / external | Missing (key) | Best live tier |
|---|---|---|---|---|
| MCP server | unified stdio + studio stdio/HTTP | downstream MCP client: none | Streamable HTTP on unified, OAuth, client/gateway role | L1 local |
| CLI / HTTP API | 34 registered commands, `/api/v1/*`, `/admin/*`, `/chat/`, `/metrics` | — | planner CLI, telegram ingest CLI (in-flight) | L1 |
| Gateway | OpenAI + Anthropic + embeddings/Ollama surfaces, routing/cache/hedging | provider APIs (keys) | Gemini surface, A2A, website-as-provider (stub errors) | L1 echo/mock, L2 0 keys |
| Website drivers | CDP/WebSocket client, one-browser, companion ext | 8 chat sites in Ali's browser | 6/8 mapping, login-gated proof | L0 guest-ready, L2 0/8 in unified* |
| Telegram | Bot API client + full section | api.telegram.org | real-bot proof; ingest CLI in-flight | L0 mock |
| News | fetch/parse/store/search/API | publisher feeds | bundled sources (0), reader client, WebSub/GDELT | L2 ingest (BBC fa/ps live, wave 14) |
| Scanner | 86 checks, DNS/TLS/ports/HTTP | target hosts | SARIF, FP rate (live matrix in-flight) | L1 loopback |
| Media | studio pipelines, 82 rust_form shapes (73 real-capable) | FFmpeg/ffprobe/flite; Blender absent; Remotion gated | weights (whisper/Kokoro/MuseTalk), Blender proof | L1 real renders |
| Skills / agent | registry + native brain/training | engine-driven seeds route to sections | SKILL.md import/export, real-task eval | L0/L1 suite |
| Alerts / monitor | webhook/ntfy/telegram channels, JSONL monitor | ntfy/webhook endpoints | email/SMTP, OTLP/Sentry export | L1 local |

\* Wave-14 table recorded website guest 1/8 in unified; wave-14
lane evidence (`evidence/wave14-news-scanner/RESULTS.md`) states
`live_verified=false` for all 8 in that check and lists the
browser proof still remaining. Both statements stand until the
parent/Ali browser proof; do not quote 1/8 without that caveat.

## 1. MCP

| Integration | Class | Evidence |
|---|---|---|
| `unified mcp` stdio server, MCP 2025-06-18, negotiates 2025-03-26 / 2024-11-05; initialize, ping, tools/list+call, resources/list+read, prompts/list+get | native | `crates/unified/src/mcp_hygiene.rs`, `main.rs` |
| Tool profiles core/website/media/all; All lists 26 (13 core + 3 meta + website_snapshot + 9 telegram), 179 media tools reachable via meta-tools, never listed wholesale (205 reachable in All) | native | `mcp_hygiene.rs` CORE/META_TOOL_NAMES; `wave10.rs` TELEGRAM_TOOL_NAMES; test asserts 17+9 listed |
| Elicitation builders (form mode) | native, **not wired** to send (sync stdio loop, no pending-request correlation) | `mcp_hygiene.rs` honesty caps |
| Ali Studio MCP stdio (2024-11-05) + loopback HTTP `POST /mcp`, bearer token, session id, no SSE stream (GET 405), 179 tools | native server; tools engine-backed per §8 | `crates/ali-studio/src/mcp.rs`, `mcp_http.rs` |
| Sampling, roots | deliberately not implemented (deprecated upstream) | `mcp_hygiene.rs` |
| Downstream MCP client / MCP gateway role, Streamable HTTP on unified, tasks, URL elicitation, OAuth 2.1 | **missing** (grep: no client code; OAuth only as a refusal in openmotion templates) | `mcp_hygiene.rs` caps |

Licence: MCP spec MIT→Apache-2.0 transition (wave-11 map) —
implement to spec. No MCP SDK dependency; hand-rolled JSON-RPC.

## 2. CLI and HTTP API surfaces

- CLI registry 34 top-level commands at snapshot (help, version,
  config, doctor, serve, console, admin-token, tls-self-signed,
  mcp, status, sites, media-tools, media-call, scan, news-fetch,
  chat, models, providers, telegram, dag-demo, repl, studio,
  news, scanner, completion, about, embed, memory, verify,
  templates, skills, brain, agent, engines) — the wave-13/14
  registry drift (skills/brain/agent/engines dispatched but
  unregistered) is closed in-tree. Native.
- HTTP: gateway `/v1/chat/completions`, `/v1/messages`,
  `/v1/embeddings`, `/v1/models`, `/health`; admin
  `/admin/*` incl. virtual-keys, ledger, usage, circuit-breaker,
  companion, media/studio/news/scan/pipeline/skills/telegram;
  screen API `/api/v1/*` (dashboard, models, providers, usage,
  monitor timeline/issues, news headlines/search, scanner
  checks/last-report, studio projects/queue/templates, telegram
  status/review-queue, orchestration runs); `/chat/` web chat;
  `/metrics` Prometheus text. HTTP/1.1 + HTTP/2 over rustls
  TLS 1.2+, mTLS option, self-signed option. Native
  (`crates/gateway/src/tls.rs`, `crates/unified/src/main.rs`,
  `wave11_api.rs`, `docs/api-wave11.md`).
- Missing/not wired: orchestration planner has no CLI command
  (wave-14 evidence); telegram ingestion/schedule CLI in-flight
  wave 15 (`crates/telegram/src/ingest_cli.rs`, mock harness);
  assumed frontend routes (media run, news fetch, scan run,
  pipeline plan, skills catalog) still need reachability audit
  (wave-14 parity §4.5).

## 3. Gateway, providers, protocols

| Integration | Class | Live |
|---|---|---|
| Inbound OpenAI chat, Anthropic messages, embeddings (OpenAI + Ollama `/api/embed` shapes), models list | native translation both ways, SSE streaming, tool-call translation | L1 echo/mock upstreams; L2 0 real keys |
| Outbound provider kinds: `openai`, `anthropic`, `echo` (builtin), `website` | openai/anthropic native clients; **website kind is an error stub** in gateway (`lib.rs` "website" arms return upstream error) — website models are not yet gateway providers | — |
| Routing: 5 strategies (strict-priority, weighted, p2c-peak-ewma, least-busy, cost-aware), credential pools, circuit breakers, quotas/reservations, rate limits, guardrails, exact cache + singleflight (opt-in, default off), hedged execution (wave 14, wired into `Gateway::handle`, opt-in, never for tools/streams) | native | L1 scripted mock upstreams (`crates/gateway/tests/wave14_hedging.rs`) |
| Virtual keys, teams, ledger, usage accounting | native | L1 |
| Gemini-shaped surface, A2A agent card/tasks, MCP gateway surface | **missing** (grep: gemini 0 code files, A2A 0) — the +1 surface for strict 2x | — |
| gRPC, GraphQL, MQTT/AMQP, Redis/Postgres/SQLite stores | **missing as integrations** (names occur only as scanner fingerprints / "free of" comments); storage is JSON/JSONL files | — |

Licence: provider APIs are services under their own terms; keys
are the user's, resolved from env at call time, never logged.
A2A Apache-2.0, Bifrost/Envoy patterns Apache-2.0 (wave-13 map).

## 4. Website drivers and browser

- Sites (8): duckai, gemma (guest, reviewed builtin maps),
  deepseek (login-gated, structural driver, guest fails closed),
  g4f, askai, t3-chat, infinall, arena (candidate maps,
  `chat_mapped=false`, dispatch fail-closed). 40 account slots
  (wave-13/14 count). Native drivers over hand-written
  WebSocket (RFC 6455) + CDP client; one-browser rule enforced
  (attach/wait/launch decisions, persistent profile, tab reuse).
- Companion Chrome extension (MV3, `companion/`): reports site
  tabs/login state to `http://127.0.0.1:17321`, opens/focuses
  one tab per site; never clicks/types/signs in/reads cookies.
  Native JS; engine = Ali's Chrome + the sites themselves.
- Proof: wave-14 guest check 59/59 code checks, no browser
  opened, `live_verified=false` all 8. Remaining L2: Duck/Gemma
  guest turns in the one browser, DeepSeek/Arena manual
  sign-in then mapping, G4F/T3 mapping, AskAI/Infinall owner
  decision, DOM drift check (evidence file lists exact steps).
- Missing: selector-drift probes (changedetection pattern,
  wave-13 map), cookie-import path in unified, any
  captcha/verification bypass — excluded by policy, never counted.

Licence/terms: sites are third-party services; use is through
Ali's own browser/session under each site's terms. No site code
copied; maps are own selectors. chromiumoxide MIT/Apache is a
pattern reference only, not a dependency.

## 5. Telegram

- Bot API client (native, rustls HTTPS to api.telegram.org):
  getMe, getChat, getChatMemberCount, getChatAdministrators,
  getChatMember, sendMessage, deleteMessage, pin/unpin,
  answerCallbackQuery, restrict/ban/unban (human-gated),
  getUpdates long polling, set/delete webhook + secret verify,
  getWebhookInfo, createChatInviteLink, approve/decline join
  requests; 429 `retry_after` honoured, flood guard, exactly-once
  dedup/journal, analytics, anti-spam/anti-scam review,
  automation + scheduled human-approved actions, evidence
  Reporting Center. 50 self-counted capabilities (wave 13),
  9 MCP tools, CLI groups.
- Live: L0 mock only, incl. wave-14 mock-live 10/10 and CLI
  transcript with fake token; `real_telegram_proven: false`.
  Ingest/webhook/review CLI surface in-flight wave 15.
- Missing: real-bot proof (needs Ali's bot + test group, token
  via secure route only); MTProto/user-client — excluded by
  policy regardless of licence (Telethon MIT noted wave 11).

Licence: Bot API implement-to-spec; grammY/aiogram/Telegraf MIT
patterns, python-telegram-bot LGPL idea-only (wave-11 map).

## 6. News

- Native: SSRF-guarded fetch (HTTP/HTTPS, HTTP CONNECT proxy +
  env proxy + `SSL_CERT_FILE` roots, fake-IP allowance wave 14;
  no SOCKS/https-proxy), gzip/deflate + charset decoding own
  code, RSS/Atom/RDF parse, JSON Feed output, OPML packs,
  dedup/cluster, fa/ps/en classify + search, 34 provinces,
  JSONL store, public API shapes, full-text extraction.
- Live L2 (wave 14): BBC Persian 29 + Pashto 14 articles
  ingested live with dedupe; CNN RSS 50 via proxy; live
  extraction 1,012 words. No live multi-source cluster yet.
- Missing: **0 bundled sources** (wave-15 candidate-feed probe
  in-flight, `crates/news/examples/wave15_probe.rs`), no
  Android/PWA reader client, no Postgres/FCM delivery (by
  design separate), WebSub push and GDELT source class not
  implemented (grep 0), news→Telegram/media distribution not
  live.

Licence/terms: feed content stays publishers'; GDELT metadata
free with citation (wave-13 map) if adopted; Miniflux
Apache-2.0 pattern, FreshRSS/RSSHub AGPL idea-only.

## 7. Scanner

- Native defensive checks: 86 catalogued (headers 26, TLS 22,
  DNS 16, cookies 10, ports 8, watch 4); own DNS (incl.
  SPF/DMARC), TLS inspection, port scan + service fingerprint,
  HTTP header/cookie audit, watch/uptime, JSON/CSV export with
  redaction. L1 loopback proof wave 14 (29/29; insecure risk 95
  vs hardened 9, no FP on 12 checked ids).
- In-flight wave 15: per-check live matrix + labelled-fixture
  false-positive accounting (`crates/scanner/src/live_matrix.rs`).
- Missing: SARIF export (grep 0; OASIS RF spec, wave-13 map),
  continuous watch/alerts live, cellular/Android scope of the
  original (absent, never claimed), offensive templates —
  excluded; community nuclei templates not bundled (dual-use).

Licence: Mozilla Observatory MPL-2.0 pattern; testssl GPL /
SSLyze AGPL idea-only; nuclei MIT pattern, own catalog only.

## 8. Media and engines

- Ali Studio catalogue: 179 MCP tools dispatchable, 178/179
  live-executed at wave 11–13 count; the 1 gated tool is
  Remotion (source-available licence, render never executed).
- rust_form shapes: 82 catalogued, 73 real-capable, 9 plan-only
  with named blockers: resolve-adapter (external app, never
  called), transcribe-cpp / transcribe-fast / whisperx / kokoro-tts
  / musetalk / eyes-index (model weights not downloaded, owner
  decision pending), remotion-render (licence-gated),
  openvideogen (out of scope). Native Rust reimplementations;
  original projects are pattern references per
  `docs/video-research-wave11/LICENCE-MAP.md` — no code copied.
- Studio layer (native): 22 templates, 11 caption styles,
  10 presets, 3 synthesized music beds, poster variants,
  natural-request planner + queue (wave 14), real MP4 render
  proven L1 (9.08 s, ffprobe-verified). Interchange native:
  EDL/FCPXML/XMEML/OTIO/CSV timeline read+write, SRT/WebVTT/ASS
  conversion, lossy fields named. (Wave-13 "OTIO round-trip"
  gate = external-tool round-trip, still unproven.)
- Engines (subprocess only, argv, never linked): FFmpeg/ffprobe
  (this machine GPL build 9.1, libx264/libass/flite; licence is
  per-binary — LGPL plain, GPL with `--enable-gpl`, nonfree
  never redistribute), Blender GPL (not installed here, plan/
  script only, render unproven), flite speech via ffmpeg,
  pdftoppm and external TTS program hooks in ali-studio.
  In-flight wave 15: engines inventory/bundling audit, native
  container probe, native SRT/WebVTT, native DEFLATE/PNG,
  media QC catalogue + recipes + native ops (counts not yet
  evidenced — do not quote).
- Missing: Blender live proof, hardware encode, weights-backed
  transcription/TTS/lip-sync (owner decision), bundled-engine
  distribution decision.

## 9. Skills, orchestration, agent

- Skills registry (last evidenced, wave-14 test assertions in
  `crates/skills/tests/wave14.rs`): 11,536 total = 11,418 native
  (277 hand-written + 11,141 templated variants) + 118
  engine-driven descriptor-only; wave-15 depth15 conversions
  in-flight, uncounted. Engine-driven seeds route to
  ali-studio/unified-media/telegram/gateway/website/news/
  scanner/orchestration/core adapters; unbound = descriptor-only,
  honestly labelled. Breadth is the hand-written count, never
  variants. Missing: Agent Skills `SKILL.md` import/export with
  per-skill licence + consent (wave-12 map).
- Orchestration native: 9 role templates, 6 DAG patterns,
  4 join modes, sub-workflows, checkpoint/HITL, per-node
  budgets, verifier/eval, deterministic planner (wave 14,
  L1 scripted-provider scenario; planner not in CLI).
  Matrix denominator unknown (B-0) — no ratio.
- Agent brain/training native: 137,279 own parameters
  (wave-13), synthetic held-out only; wave-14 retrain in code.
  No external model embedded. Missing: real labelled outcomes,
  ≥200-case eval gate, autonomy measurement.
- Monitor/alerts native: one JSONL bug monitor, 10 built-in
  sections (skills/engines/agent still fold into core/media/
  orchestration), 59 capabilities, 36-fault catalog; alert
  channels webhook + ntfy + telegram. Missing: email/SMTP,
  OTLP/Sentry export (grep 0), per-section live matrix in monitor.

## 10. Dependencies and subprocess inventory

- Direct crates (Cargo.toml evidence): serde/serde_json
  everywhere; rustls + webpki-roots + rcgen (gateway/news/
  telegram), h2/http/bytes/tokio/tokio-rustls (gateway),
  tokio/ab_glyph/unicode-bidi/rhai/thiserror (ali-studio).
  Workspace licence MIT OR Apache-2.0; ali-studio carries
  LICENSE-MIT + LICENSE-APACHE. Bundled Liberation Sans is OFL
  (ali-studio Cargo.toml note).
- Gap: no cargo-licence audit output in repo (grep) — transitive
  licence list is **not evidenced**; generate before any
  distribution. ring/rustls/tokio etc. are permissive-family by
  reputation only; do not quote without the audit.
- Subprocesses found by grep: ffmpeg, ffprobe, pdftoppm,
  chrome (one-browser launch), generic engine/TTS program
  hooks, Blender via engines crate plan. All argv-only.

## 11. Conversion roadmap toward live 2x

Order = (2x-gate value × sections unlocked) ÷ risk, from the
wave-13/14 gates. P0 is proof, not patterns; breadth before P0
repeats the MaxRouter lesson. Full table: `parity/CAPABILITY-2X.md`.

**P0 — close honesty gaps (no new integration)**
1. Website guest L2: Duck + Gemma turns in the one browser;
   then DeepSeek/Arena manual sign-in mapping; G4F/T3 mapping;
   AskAI/Infinall owner decision. Gate: 8/8 live or honestly
   fail-closed with evidence, drift probes scheduled.
2. Telegram real-bot proof (Ali's bot/test group, secure token
   route), then ingest CLI (in-flight) wired + proven.
3. Real Windows install/run/uninstall + browser proof.
4. B-0 denominators: Matrix inventory, MaxRouter command surface.
5. Scanner FP rate + per-check live matrix (in-flight) so
   86 checks can be compared to 42 plugins like-for-like.

**P1 — convert stubs/descriptors to live native paths**
6. Gateway: website kind stub → real website-model provider
   (after P0.1); +1 protocol surface (Gemini-shaped or MCP/A2A
   gateway with per-key tool filtering); real provider key L2;
   cache hit-rate + cost-routing measured, not asserted.
7. News: bundled source pack (≥50 with health scoring; GDELT
   metadata class as one source), publish→alert <5 min,
   news→Telegram and news→media as human-gated typed actions.
8. Skills: bind remaining descriptor-only adapters section by
   section as each section goes live; hand-written 277 → ≥300;
   SKILL.md import/export with licence + consent. Never count
   variants as breadth.
9. Media: recipes/QC (in-flight) evidenced to ≥25 recipes /
   ≥30 QC checks; native render path removing Remotion gate
   for common cases; Blender proof or explicit drop; weights
   decision (whisper/Kokoro) by owner, with licence + size.
10. Orchestration: planner into CLI, crash-resume fault
    injection, HITL via Telegram live (after P0.2), templates
    9 → 18 as data.

**P2 — interchange and observability**
11. SARIF export (scanner + monitor), selector-drift probes,
    monitor taxonomy for skills/engines/agent, per-section live
    matrix recorded in monitor, cargo-licence audit in repo.
12. Cross-section live links ≥6 (M1 gate): website→gateway,
    news→media, news→Telegram, HITL→Telegram,
    scanner→monitor alerts, skills→engines. Currently 0 at L2.

Explicitly never: captcha/verification bypass, fake accounts,
second browser, spam/fake reporting, offensive scanning,
bundling GPL/AGPL/source-available code or community scanner
templates, embedding an external model as the agent brain.
