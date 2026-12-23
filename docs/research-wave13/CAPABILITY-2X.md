# 2x-peer capability table — wave 13, lane I

Date: 2026-12-22. Local only, v0.1, no GitHub/push. No cargo build was
run in this lane. Sources: `docs/research-wave12/CAPABILITY-COUNTS.md`,
`docs/research-wave11/CAPABILITY-COUNTS.md` + `ROADMAP-10X.md`,
`parity/` analyses, wave-12 section docs, and one light recount with
`tests-live/wave12-counts.sh` on 2026-12-22. The tree was moving
(other lanes), so the recount is a snapshot: non-vendored Rust
168,483 lines / 1,342 `#[test]` attributes (wave-12 research snapshot:
157,646 / 1,274), scanner 81 catalogued checks, media 179 tools,
CLI registry 30 commands, monitor 51 capabilities / 36 faults
(wave-12 doc: 50 / 34). Re-run the script at integration; do not
quote line/test counts as capability ratios.

## 1. Counting method (reproducible, anti-inflation)

Unchanged from wave 11 §1, restated so this table stands alone:

- **One capability = one user- or agent-reachable unit**, counted once
  at its primary surface (protocol surface, mapped site, MCP tool,
  catalogued check, role template, Bot API method, CLI command…).
- **Lines, test attributes, pub fns, parameters and templated variants
  are depth signals, never the ratio.** Skills variants (9,321 of
  9,640) and agent-brain parameters (137,279) must never be quoted as
  breadth.
- **Unknown denominator = no ratio.** Matrix and the MaxRouter command
  surface were never inventoried (backlog B-0, still open); any ratio
  for them is void until counted.
- **Live depth is separate from breadth.** Mock/fixture proof is
  labelled mock; a capability counts toward a *peer* claim only when
  live-proven in the real environment (live-proof rule).
- **Strict 2x** below = twice the original's countable inventory in
  the same unit. Where strict doubling is clutter (358 media tools)
  or undefined (no original), a **credible 2x-peer gate** is given
  instead, using the wave-11 power index (original = 100, 2x = 200;
  M1 gate: ≥6 cross-section links live-proven, autonomy ≥50% of
  sampled real tasks end-to-end). Both numbers are shown; neither may
  be quoted without its label.

## 2. The table

| Section (original) | Original count (evidence) | Unified at wave-12 end | Ratio today | Strict 2x requires | Credible 2x-peer gate (breadth + live + integration) |
|---|---|---|---|---|---|
| Gateway (NexaRoute) | 2 inbound protocols; 83,628 lines / 62 units / 913 test files (`parity/nexaroute-analyze.md`) | 3 protocol surfaces (OpenAI, Anthropic, embeddings/Ollama), 5 public + ~21 admin endpoints, 5 routing strategies, 36,707 lines / 366 tests (recount) | protocols **1.5x**; logic ~92% / live ~88% (wave-10 est.) | **4 protocol surfaces** (+1: Gemini-shaped or A2A/MCP gateway surface), each live-proven | 4 surfaces + exact-match cache with reported hit rate + website models as gateway providers live (B-5/B-9) + measured cost-routing saving |
| Orchestration (Matrix) | **unknown** — private, never inventoried | 9 role templates, 6 DAG patterns, 4 join modes, checkpoint/HITL/memory/verifier/eval; 21,429 lines / 178 tests | **no ratio possible** | undefined until B-0 counts Matrix | Proxy only (not a peer claim): 18 templates, 12 DAG patterns, durable crash-resume fault-injection proven, HITL via Telegram live |
| Website (MaxRouter) | 8 sites, multi-account, ~105k lines JS; command surface **unknown** | same 8 sites, 40 account slots, one-browser CDP, fixture checklist 28/28; 20,586 lines / 219 tests; **live guest paths 1/8** | sites **1.0x**; live 0.125x | **16 mapped sites**, each evidenced + fail-closed | First 8/8 live-proven on Ali's browser/network (B-2), then 12–16 sites + selector-drift detection + website models as gateway/orchestration agents |
| Media (Ali Studio) | 179 MCP tools | 179/179 dispatchable, 178/179 live-executed (Remotion licence-gated); +16 studio templates, 8 caption styles, batch queue, native ingest/subtitle/dub; engines: FFmpeg live, Blender plan-only | tools **1.0x**, live 0.99x, plus net-new | 358 tools — **rejected as clutter**, do not pursue | 179 kept + ≥25 end-to-end recipes (M2) incl. news→video, ≥30 automated QC checks, OTIO import round-trip, native programmatic render removing Remotion gate for common cases |
| News (Afghanistan News) | backend ~14k lines Go + Android app; source count not inventoried | 14,923 lines / 119 tests, 34 provinces, OPML, editorial CRUD, fa/ps search, JSON Feed; **0 bundled sources, no Android client** | stages ~0.8x est.; sources 0 | undefined (no source denominator); Android parity missing entirely | ≥50 bundled sources with health scoring (M2; 100 at 10x), publish→alert <5 min, outputs to media bulletin + Telegram, documented public API + PWA/Android reader |
| Scanner (Mr Scanner) | 42 plugins incl. Android cellular (`parity/mr-scanner-analyze.md`) | **81 catalogued checks**, 6 categories, desktop/loopback scope; 11,604 lines / 95 tests | 81/42 = **1.93x nominal** — check ≠ plugin, narrower scope; closest to 2x, **not like-for-like** | **84 like-for-like validated checks** (+3 nominal) with measured false-positive rate | ≥120–150 checks (email-auth/TLS/DNS depth) + continuous uptime/cert watch with alerts + SARIF export; defensive/own-network only, cellular/bypass never |
| Telegram (TMA) | no shipped original; spec baseline | 15 Bot API methods wrapped (wave-11 count), automation/analytics/Reporting Center, wave-12 backoff/`retry_after`/readiness hardening; 7,951 lines / 60 tests; **real Telegram proven: 0** | N/A; live 0% — largest honesty gap | undefined | Real-bot proof complete (B-1) + ≥30 human-gated automation rules + flood-safe sender + news→channel and HITL-approval integrations live |
| Skills (new) | — | 9,640 registry entries = **146 hand-written** + 9,321 templated variants + 173 engine-driven (wave-12 honest split) | net-new; breadth = 146 + 173 descriptors | n/a (no original); doubling variants would be fake | ≥300 hand-written native skills with distinct computed artifacts + Agent Skills `SKILL.md` import/export with per-skill licence + consent gate |
| Agent brain/training (new) | — | 137,279 native parameters; held-out section accuracy 1.0000 (n=720, synthetic), v2 0.9150 (n=200), probe 30/30; dataset 6,120 | net-new; synthetic-template scope only | n/a | Real labelled run outcomes feeding gated learning + eval ≥200 cases as release gate + autonomy ≥50% sampled real tasks (M1) |
| Frontend/CLI/MCP/monitor (core) | — | 30 CLI commands (registry; skills/brain/agent/engines dispatched but unregistered — drift), 201 MCP tools (wave-11 catalogue), web console + `/chat/` + `/api/v1/*`, monitor 51 capabilities / 36 faults, taxonomy still 9 sections (telegram/skills/engines/agent missing) | net-new | n/a | Every section in monitor taxonomy + fault catalog, 100% user-path event coverage, registry/help drift closed, real Windows install/run/uninstall proven (B-3) |

## 3. Honest reading

- **No section is 2x on a like-for-like inventory, and none is 10x.**
  Scanner 1.93x nominal is nearest and must always carry its
  qualifiers (different unit, desktop-only). Gateway protocols 1.5x;
  media/website 1.0x with net-new surface around them; news ~0.8x
  with the two biggest holes (0 sources, no client); telegram live 0.
- Wave 12 moved depth, not breadth ratios: skills hand-written
  48 → 146, studio templates 10 → 16, scanner 78 → 81 checks,
  agent held-out 0.8056 → 1.0000 on synthetic data, telegram
  readiness hardening. That is parity/depth progress (M0), not
  multiplier progress.
- The binding constraint on every 2x claim is **live proof, not
  code**: real Telegram (0), login-gated websites (1/8 guest),
  real Windows, and the two missing denominators (Matrix, MaxRouter
  commands). Breadth added before those close would repeat the
  MaxRouter lesson.
- Cheapest strict-2x wins, in order: scanner +3 validated checks
  (nominal only — still needs FP measurement to be like-for-like),
  gateway +1 protocol surface, website sites 8 → 12 → 16 (only with
  evidenced mapping). Media/news/telegram/orchestration 2x is an
  integration-and-live-proof gate, not a count-doubling exercise.

## 4. What wave 14 should count before claiming anything

1. B-0 denominators: Matrix module/template inventory, MaxRouter
   command surface — publish counts, then ratios become computable.
2. Per-section live-depth numerator/denominator (proven paths /
   enabled paths), recorded in the monitor, not in prose.
3. Cross-section link count (M1 needs ≥6 live): website→gateway,
   news→media, news→Telegram, orchestration HITL→Telegram,
   scanner→monitor alerts, skills→engines are the candidate six.
4. Scanner false-positive rate on a labelled fixture set, so 81
   checks can be compared to 42 plugins honestly.
