# Capability counts — unified vs originals (wave 11, lane 12)

Date: 2026-12-22. Local only, v0.1, no push. English only (shipped-surface
safe). Method: direct grep/wc counts on this tree today + wave-10 parity
estimates in `BUILD-REPORT-FA.md` (wave-10 section) + `parity/` analyses +
`docs/research-wave10/`. Where an original was never counted, this document
says **unknown** — no invented denominator, no invented ratio.

## 1. How a capability is counted (inventory definition)

One capability = one user- or agent-reachable unit, counted once at its
primary surface:

| Section | Countable unit | Not counted |
|---|---|---|
| Matrix / orchestration | role template, DAG pattern, memory kind, verifier layer, HITL gate, eval harness | internal pub fns (reported separately as depth signal) |
| MaxRouter / website | mapped site, account slot, live-proven chat path | selector count (drift-prone) |
| NexaRoute / gateway | protocol surface, public endpoint, routing strategy, admin endpoint | provider instances (config, not code) |
| Ali Studio / media | MCP tool in catalogue, end-to-end recipe/pipeline | vendored lines |
| Afghanistan News | pipeline stage, category/province set, API/CRUD surface, feed source | article count |
| Mr Scanner | catalogued check (`check!` entry), watch type | plugin count of original where Android-only |
| Telegram / TMA | Bot API method wrapped, CLI group, MCP tool, reporting state | message volume |
| Core / unified | top-level CLI command, MCP tool, console surface, monitor event family | lines of code |

Depth signals (lines, `#[test]` attributes, pub fns) are reported beside the
inventory, never as the ratio. Live depth = share proven in a real
environment per the live-proof rule; mock/fixture proof is labelled mock.

## 2. Whole-project counts today (measured 2026-12-22)

- Non-vendored Rust: **126,030 lines** in 9 crates (core 10,833; gateway
  34,782; media 7,322; news 11,831; orchestration 18,516; scanner 9,932;
  telegram 3,453; unified 10,316; website 19,045) + vendored Ali Studio
  core 206,493 lines / 403 files.
- Test attributes: **1,063** non-vendored (gateway 332, website 191,
  orchestration 144, core 96, news 90, scanner 78, unified 54, media 47,
  telegram 31) + 2,331 in ali-studio. Attribute count ≠ green count; last
  integrated green figure is wave 10's report.
- CLI: **18 top-level commands** (`config doctor serve console admin-token
  tls-self-signed mcp status sites media-tools media-call scan news-fetch
  chat models providers telegram dag-demo`, counted in `print_help`,
  `crates/unified/src/main.rs`) + `--version`. Wave 10 audit counted 15;
  `chat` gained model/stream/json, `models`/`providers`/`telegram` added.
- MCP: **201 tools** total catalogue (22 unified incl. 9 `telegram_*` +
  179 media, wave-10 report; default profile lists a filtered subset,
  media reached via lazy tool search).
- HTTP: 5 public gateway endpoints (`/health`, `/v1/models`,
  `/v1/chat/completions`, `/v1/messages`, `/v1/embeddings`) + ~21 admin
  endpoints + `/metrics` + `/console` + `/chat/` web chat (endpoint
  literals grepped in `crates/unified/src/main.rs`).
- One monitor file (`bugs.jsonl`) for all sections; doctor 28 checks
  (15 pass / 13 warn / 0 fail in wave-10 installed audit).

## 3. Per-section inventory: original vs unified today

| Section | Original inventory (evidence) | Unified today (measured) | Breadth ratio | Logic / live parity (wave-10 est.) |
|---|---|---|---|---|
| Gateway (NexaRoute) | 83,628 source lines / 299 files / 62 units, 913 test files (`parity/nexaroute-analyze.md`); 2 inbound protocols, admin UI, OIDC | 34,782 lines, 332 tests; 3 protocol surfaces (OpenAI, Anthropic, embeddings incl. Ollama translation), 5 public + ~21 admin endpoints, 5 routing strategies (strict-priority, weighted, p2c, least-busy, cost) + failover, virtual keys/teams/budgets, HTTP/2 in+out, mTLS | protocols 3/2 = **1.5x**; lines 0.42x (not a capability) | logic ~92% / live ~88% |
| Orchestration (Matrix) | private, dozens of TS modules — **exact count unknown**, never inventoried | 18,516 lines, 144 tests; **9 role templates** (planner…summarizer, grepped ids), DAG + checkpoint v2 + HITL + episodic/vector memory + verifier + eval harness | **unknown** (no denominator) | ~80–88% |
| Website (MaxRouter) | 8 sites, multi-account, ~105k lines JS (wave-10 doc) | 19,045 lines, 191 tests; **same 8 sites** (duckai, gemma, deepseek, g4f, askai, t3-chat, infinall, arena), 5 accounts/site = 40 slots, one-browser CDP, exactly-once; mapped: duckai/gemma/deepseek, 5 fail-closed | sites 8/8 = **1.0x**; live-proven guest paths 1/8 (Gemma; Duck.ai HTTP 418 on this network) | logic ~75% / live: guest only |
| Media (Ali Studio) | **179 MCP tools** | 179/179 dispatchable in-binary (asserted in `crates/media`), **178/179 live-executed** (Remotion licence-gated), + native ingest/subtitle/dub pipeline and studio render not in original catalogue | tools **1.0x**, live 0.99x, plus net-new pipelines | dispatch 100%, live 178/179 |
| News (Afghanistan News) | backend ~14k lines Go + separate Android app (wave-10 doc) | 11,831 lines, 90 tests; ingest/dedup/SimHash/classify (frozen category set + **34 provinces**), OPML round-trip, editorial CRUD + review lock, fa/ps search; no Postgres/FCM/Android client | stages ~0.8x est.; sources: user-configured, **0 bundled** | ~80–85% |
| Scanner (Mr Scanner) | core 5,809 lines / 46 files / 18 units (`parity/mr-scanner-analyze.md`), 42 plugins incl. Android cellular/zero-rating | 9,932 lines, 78 tests; **62 catalogued checks** (`check!` count in `crates/scanner/src/catalog.rs`, 6 categories: headers/tls/dns/ports/cookies/watch), loopback-only default, watch/uptime | checks 62 vs 42 plugins = **1.48x nominal** (units differ: check ≠ plugin; desktop-only scope) | desktop ~85% |
| Telegram (TMA) | **no shipped original** — proposal/spec only; standalone build stopped, handoff spec is the baseline | 3,453 lines, 31 tests; 15 Bot API methods wrapped (getMe…declineChatJoinRequest, grepped), 6 CLI groups, 9 MCP tools, evidence Reporting Center (6-state machine), anti-scam review queue; **real Telegram proven: 0** (mock only, binary itself reports `real_telegram_proven: false`) | **N/A** (spec baseline, not a product) | mock-complete / real 0% |
| Core/console/monitor | — (new in unified) | 18 CLI commands, 201 MCP tools, admin console + `/chat/` web chat, unified monitor ~95% mechanism (wave-10) | net-new | monitor ~95% |

## 4. Honest ratio reading

- **No section is 10x today. No section is even 2x on a like-for-like
  inventory.** Best breadth ratios: gateway protocols 1.5x, scanner checks
  ~1.48x nominal, media/website 1.0x with net-new pipelines/slots around
  them. Most sections sit at 75–92% logic parity and lower live parity.
- Two denominators are still missing (Matrix inventory, MaxRouter command
  surface). Until counted, any Matrix/MaxRouter ratio claim is void —
  counting them is backlog item B-0 in `ROADMAP-10X.md`.
- Telegram has no original to beat; its "10x" must be defined against the
  TMA spec inventory, and its live depth is currently zero — the single
  largest honesty gap in the table.
- The 10x path therefore cannot come from breadth alone (1,790 media tools
  would be clutter). It comes from the wave-10 power index: parity (100) +
  breadth + live depth + autonomy + **integration** (originals score 0
  there — a standalone tool cannot call the other six sections) + quality
  + reach. `ROADMAP-10X.md` turns that into gated numbers.
