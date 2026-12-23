# 2x-peer capability table — wave 16 (live-proven weighting)

Date: 2026-12-22, snapshot 16:14 UTC. Local only, v0.1, no
GitHub/push. Supersedes the wave-15 draft of this file (written
mid-flight at 11:44 UTC, in-flight lanes uncounted) and the
wave-13 table in `docs/research-wave13/CAPABILITY-2X.md` (kept as
history). This wave-16 edition folds in the **integrated wave-15
state**; no wave-16 lane code is counted. Sources: wave-15
integration results in `BUILD-REPORT-FA.md` (wave-15 section),
`evidence/wave15-lane-h/scanner-live-matrix.json`,
`evidence/media-wave15/EVIDENCE.md`, code/test assertions
(`crates/skills/tests/wave14.rs` wave-15 counts,
`crates/news/src/bundled.rs`, `crates/engines/src/lib.rs`
capability table, `crates/media/src/{recipes,studio_recipes,qc,studio_qc}.rs`),
`docs/research-wave15/INTEGRATION-INVENTORY.md`, and a light
recount at snapshot (`tests-live/wave12-counts.sh`, grep only, no
build): non-vendored Rust 209,042 lines / 1,511 `#[test]`
attributes, scanner 86 catalogued checks, media 179 tools, CLI
registry 34 commands, monitor 60 capabilities / 36 faults.
Lines/tests are depth signals, never capability ratios.
Conversion roadmap: `docs/research-wave16/ALIGNED-RESEARCH.md`.

## 1. Counting method (anti-inflation, live-proven weighting)

Unchanged in spirit from waves 11–15, tightened where wave 15
exposed ambiguity:

- **One capability = one user- or agent-reachable unit**, counted
  once at its primary surface. Lines, tests, pub fns, parameters
  and templated variants are depth, never breadth. A capability
  that exists in a crate but is **not wired into a reachable
  path** (e.g. MCP elicitation builders, not wired to send;
  descriptor-only skill seeds) counts as nominal-only and is
  flagged, not silently included.
- **Unknown denominator = no ratio** (Matrix, MaxRouter command
  surface: backlog B-0, still open). **Self-baseline growth is
  not a peer ratio** (telegram 24→50 vs its own wave-12 count).
- **Live tiers.** L0 = unit/mock/fixture proof. L1 = proven in
  the real local environment (real binary, real files, real
  engine such as FFmpeg, loopback targets). L2 = proven in the
  real external environment (signed-in site, real Telegram bot,
  real provider key, real Windows, Ali's machine/network).
  Proof earned in a *different* product (e.g. MaxRouter guest
  proof) does **not** transfer into this table.
- **Nominal ratio** = nominal unified count / original count.
  **Live-weighted ratio** = live-proven unified count (tier
  named) / original count. Both are shown; neither may be quoted
  without its label and tier. A section is a **2x peer** only
  when the live-weighted ratio reaches 2 in the same unit and
  scope, or the credible gate (breadth + live + integration,
  original=100, 2x=200, M1: ≥6 cross-section links live-proven,
  autonomy ≥50% of sampled real tasks) is met.
- **Engine work is labelled, never native.** Engine-driven rows
  (FFmpeg encode, Blender render, weights-backed speech) may
  count toward *capability* at their live tier, but never toward
  *native* counts. Native/engine/unproven splits are stated
  wherever a count mixes them.
- **Catalogued ≠ run.** Recipes/checks/templates are reported as
  catalogued and, separately, how many were actually executed
  end-to-end in evidence. Only the executed number is live.
- **In-flight lane code is named, never counted**, until
  integrated with evidence (the wave-15 draft rule; this edition
  is the first where wave-15 lanes pass that bar).

## 2. The table (wave-15 integrated state, wave-16 edition)

| Section (original) | Original | Nominal now | Nominal ratio | Live-proven | Live-weighted ratio | Gap to credible 2x |
|---|---|---|---|---|---|---|
| Gateway (NexaRoute) | 2 inbound protocols | 3 protocol surfaces (OpenAI, Anthropic, embeddings/Ollama), 5 routing strategies, hedged executor wired into buffered **and streaming** chat paths (opt-in, commit-point racing, socket-cancelled losers), exact cache opt-in, reservation TTL; website provider kind still an error stub | protocols **1.5x** | L1: 3 surfaces vs local/echo/mock providers, streaming hedge winner 75–110 ms with exactly-once usage; L2: 0 real provider keys | 1.5x @L1, **0 @L2** | +1 surface (Gemini-shaped or MCP/A2A) live, website models as providers live (stub today), measured cache/cost win |
| Orchestration (Matrix) | **unknown** | 9 role templates, 6 DAG patterns, 4 join modes, sub-workflows, per-node budgets, checkpoint/HITL, native planner (not in CLI) | **no ratio** | L1: local checkpoint/fault-recovery runs, scripted provider; L2: 0 | — | B-0 denominator first; then planner in CLI, crash-resume fault injection, HITL via Telegram live |
| Website (MaxRouter) | 8 sites | same 8 sites, 40 account slots, 2 reviewed guest maps, 6 fail-closed, 227 tests, drift/fail-closed holes closed wave 15 | sites **1.0x** | L2 guest in unified: **0/8 proven** — wave-14 guest check `live_verified=false` 8/8; wave 15 browser was not on CDP and no second browser was opened (one-browser rule), so guest proof is still owed; login-gated 0/8 | **0 @L2** (the earlier 1/8 / 0.125x is withdrawn: it rested on proof outside this product) | 8/8 live on Ali's browser/network first, then 12–16 evidenced sites + drift detection |
| Media (Ali Studio) | 179 MCP tools | 179/179 dispatchable + 22 templates, 11 caption styles, 10 presets, 3 music beds, poster variants, natural-request planner/queue; **29 native ops** (6 engine ops labelled), **76 media QC checks + 24 studio QC checks** catalogued, **10 media recipes catalogued (6 run end-to-end in evidence) + 12 studio recipes** validated | tools **1.0x** + net-new depth | L1: 178/179 tools executed (Remotion licence-gated), real FFmpeg MP4 renders, render QC 36/36 on the wave-15 social-short evidence; L2: 0 (no Windows/Blender) | **0.99x @L1** | ≥25 recipes *run* end-to-end (6 today), OTIO external round-trip, native render removing Remotion gate, Blender proof or explicit drop |
| Engines (new, cross-cutting) | — | capability table 22 rows: **13 native + 8 FFmpeg-engine + 1 Blender-unproven**; native PNG decode (own DEFLATE), SRT/WebVTT, MP4/MOV container probe added wave 15; JPEG/WebP decode, compressed audio, caption burn-in stay engine-driven | net-new | L1: FFmpeg rows on real renders; Blender 0 (not installed) | — | Native JPEG/WebP slice or honest permanent engine label; hardware-encode probe; bundled-engine licence audit before distribution |
| News (Afghanistan News) | Go backend + Android app; sources uncounted | 34 provinces, RSS/Atom/RDF + JSON Feed/OPML, fa/ps search, proxy fetch, **7 bundled sources** (BBC fa/ps/Asia/World, Al Jazeera, Khaama, Ariana — live-verified at bundling; Pajhwok/TOLOnews probed, failed, deliberately excluded), no reader client | stages ~0.8x est. | L2: ingest proven (BBC fa 29 + ps 14, CNN 50 via proxy, wave 14); wave 15: 7/7 bundled sources live-healthy, 148 articles, live multilingual cluster; labelled clustering sample precision/recall 1.00/1.00 is **self-made**, not an external benchmark | **<0.8x** | ≥50 bundled sources w/ health, publish→alert <5 min, media/Telegram outputs, reader client |
| Scanner (Mr Scanner) | 42 plugins incl. Android cellular | **86 catalogued checks** (headers 26, TLS 22, DNS 16, ports 8, cookies 10, watch 4), desktop/loopback scope | 86/42 = **2.05x nominal** — check ≠ plugin, narrower scope | L1: **83/86 checks live-proven**, 3 negative-only, 0 unproven; false-positive rate **0.0** on labelled fixtures (35 cases) and live matrix (45 cases); cellular scope absent. Even the raw live arithmetic 83/42 = 1.98 is below 2 | **<2x, not like-for-like** | ≥120 checks in same unit discipline + continuous watch/alerts + SARIF; defensive only; cellular scope never claimed |
| Telegram (TMA) | no shipped original | 50 self-counted capabilities, scheduled human-approved automation, flood control, **ingest/webhook/review CLI wired** (wave 15), mock end-to-end 12/12, 82 tests, real-binary `telegram ingest status` smoke green | N/A (self-baseline only) | L0 mock only; **real Telegram 0** | **0** | Real-bot proof (Ali's bot + test group), then ≥30 human-gated rules + news→channel/HITL live |
| Skills (new) | — | 12,202 registry = 12,129 native (**358 hand-written** + 11,771 templated variants) + **73 engine-driven descriptor-only** (test-asserted) | net-new; breadth = 358 | L1: native asserted executable/tested by suite; variants proven distinct, not breadth; 73 descriptor-only honestly refuse without adapters | — | Hand-written gate ≥300 now passed (358); next: bind 73 descriptor-only section-by-section as sections go live + SKILL.md import/export w/ licence + consent |
| Agent brain (new) | — | 137,279 native parameters, round-5 training; held-out v5 0.8947 (wave-14 recipe 0.8237 on same set), shipped-sim 0.9000, safety refusal 40/40, false-refusal 0, clarify 20/20, argument extraction 88/88 | net-new, synthetic scope | L0 synthetic; L2 real tasks 0 | — | Real labelled run outcomes, eval gate ≥200 cases, autonomy ≥50% sampled tasks |
| Frontend / CLI / monitor (core) | — | 8 web pages, **34 CLI commands**, monitor **60 capabilities** / 36 faults, MCP catalog 207 and 38 admin routes (wave-15 integration report), 4 dead POST routes + 11 hidden routes fixed, frontend zero dead endpoints, 18 screenshots | net-new | L1: headless-Chromium interactions vs mock gateway, monitor fault cycle local; L2: real Windows/browser/Ali machine 0 | — | Every section in monitor taxonomy (skills/engines/agent still missing), Windows install/run/uninstall proven |

## 3. Honest reading

- **No section is a live-weighted 2x peer, and none is 10x.**
  The two nominal crossings must never be quoted bare: scanner
  **2.05x nominal** (different unit, desktop-only scope — and
  now that per-check live proof exists, the live count 83/42 =
  1.98 is *below* 2 even before the unit objection) and telegram
  **2.08x vs its own wave-12 count** (no original exists; live
  proof is still zero).
- Wave 15 moved **proof quality**, not ratios: scanner FP rate
  and per-check live matrix (the wave-14 table's cheapest honest
  step, now done), media QC/recipes/native ops evidenced,
  gateway streaming hedging live at L1, news 0→7 bundled sources
  with live health and a live multilingual cluster, telegram CLI
  surface wired (mock-proven), skills hand-written 277→358
  (crossing the ≥300 gate), engines 13 native / 8 engine / 1
  unproven with three new native slices, monitor 59→60.
- One **downgrade** is recorded deliberately: website
  live-weighted goes 0.125x → **0**, because the 1/8 guest claim
  was not proven inside this product and wave 15 could not run
  the browser proof (no CDP browser; one-browser rule forbids a
  second). The binding constraints are unchanged: website and
  telegram L2, gateway real-provider L2, real Windows.
- Cheapest honest 2x progress, in order: (1) website guest
  paths → 8/8 on Ali's network/browser (unlocks gateway website
  provider + cross-section links); (2) telegram real-bot proof
  (unlocks HITL/news distribution links); (3) gateway +1
  protocol surface with a real provider key (L2); (4) scanner
  86→≥120 checks under the same live-matrix discipline so the
  unit gap, not proof, is the only objection; (5) media recipes
  run 6→≥25; (6) B-0 denominators. Breadth before L2 proof
  repeats the MaxRouter lesson.

## 4. What to count next (before claiming anything)

1. Per-section live matrix (proven paths / enabled paths)
   recorded in the monitor, not prose — scanner and media QC
   now have matrices; website sites and telegram capabilities
   are next.
2. B-0: Matrix inventory + MaxRouter command surface.
3. Cross-section live links (M1 needs ≥6): website→gateway,
   news→media, news→Telegram, HITL→Telegram,
   scanner→monitor alerts, skills→engines. Currently 0 proven
   at L2.
4. Reachability audit: nominal capabilities not wired into a
   user path (MCP elicitation builders, orchestration planner
   CLI, 73 descriptor-only skills) listed separately from
   reachable ones in every future table.
5. Cargo licence audit output in repo (transitive licences are
   still not evidenced) before any distribution claim.

## 5. Wave-16 integration update (2026-12-22, local, no GitHub)

Counts changed; ratios did not cross 2x anywhere live-weighted.
Workspace tests excluding ali-studio: **1588 passed, 0 failed,
13 ignored** (core timing suite also green quiet single-threaded,
113/113). English-only gate source+dist PASS 0 findings;
verify-release PASS 0 failures/0 warnings; install/full-uninstall
audit PASS.

- Skills **12,227** = 12,194 native (423 hand-written + 11,771
  templated variants) + 33 engine-driven; executable 12,217,
  descriptor-only 10 (live `skills count` on shipped binary).
- Engines **16 native + 8 FFmpeg-engine + 1 Blender-unproven**.
- Brain round 6: 137,279 native parameters, held-out v6
  0.8550 -> 0.9767, shipped-sim 0.9696, safety 80/80; shipped
  binary `brain eval` live: 0.1111 -> 0.9639 (720 held-out,
  16,140 train, skill F1 0.8412). Synthetic scope only.
- Gateway: Ollama/Gemini/Azure native surfaces + Responses /
  count_tokens / models-id; 422 tests. Real-provider L2 still 0.
- Orchestration mission runner: 211 tests, live 247-event audit.
- Website CDP wire hardening: 247 tests; guest still unproven
  (no browser opened; one-browser rule), login-gated 0/8.
- News: SSRF/search/editorial hardening, live BBC fa 29 + ps 14,
  clustering 1.0 on labelled sample; Khaama feed currently
  returns HTML (broken upstream, labelled, not counted healthy).
- Scanner **99 checks, 96 live-proven, FP 0**, 101 tests.
  Nominal 99/42 = 2.36x and live 96/42 = 2.29x are still
  check-vs-plugin, desktop-only scope: **not** a like-for-like
  2x peer claim.
- Telegram: analytics trend/rollup, automation validation/
  explain, ingestion health/pending-aging now wired into CLI
  (`telegram health`, `analytics trend|rollup`,
  `automation explain|validate`), admin/console payload and
  read-only MCP tools; mock 9/9, 88 tests. Real Telegram 0.
- Media: 28 templates, 51 native ops, 100 QC checks, 16
  recipes, real MP4 evidence in `evidence/wave16-studio/`.
- Monitor **65 capabilities**, adversarial fixes; frontend
  console tabs/studio plan/skills detail, 23 screenshots, no
  dead endpoints (coordinator smoke: /health, /console, /chat/,
  /admin/telegram, /api/v1/telegram/status, /api/v1/dashboard,
  /admin/skills all 200 on shipped binary).
- Packages v0.1: Linux tarball 20,779,064 bytes
  sha256 efcbf4fadee126d7bd23cd933a166ad9aebd55098ee0b1f62baf52e2d5d2c54d;
  Windows exe 76,341,760 bytes
  sha256 4b864b0f05ee3da5cc1276f4df790446bf7e3e65865894637d0cfc2e8de49e97;
  Windows setup 16,627,647 bytes
  sha256 6da115fd2fb200832e54c29e870f0f6e58e7808346b9978edc634fda828a4a06.
  Windows exe is larger: low-memory cross-build (ali-studio/
  skills/media/unified opt-level 0, codegen-units 64) after OOM
  at higher settings; real Windows run still unproven, setup
  unsigned.

Honest reading unchanged: **no section is a live-weighted 2x
peer and none is 10x**; binding constraints remain website/
telegram/gateway L2 and real Windows.
