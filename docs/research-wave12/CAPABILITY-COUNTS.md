# Capability counts — unified vs originals (wave 12, lane 9)

Date: 2026-12-22. Local only, v0.1, no push. English only. Method:
`tests-live/wave12-counts.sh` recount today + wave-11 section reports
(`docs/*-wave11.md`) + `docs/research-wave11/CAPABILITY-COUNTS.md`
denominators. Counting unit definition is unchanged from wave 11 §1:
one user/agent-reachable unit at its primary surface; lines/tests are
depth signals, never the ratio; unknown denominator = no ratio.

## Whole-project counts today (measured, moving target)

Other wave-12 lanes were editing during the recount; treat as a
snapshot, re-run `tests-live/wave12-counts.sh` at integration.

- Non-vendored Rust: **157,646 lines**, **1,274 `#[test]` attributes**
  (gateway 36,035/351; orchestration 21,109/171; website 20,179/213;
  news 14,642/114; unified 14,252/62; core 12,565/106; scanner
  11,026/91; media 11,475/69; telegram 6,189/45; skills 4,521/11;
  engines 3,134/25; agent-brain 1,777/6; agent-training 742/10).
  Vendored Ali Studio core apart: 216,560 lines / 2,438 tests.
  Attribute count is not a green count; no suite was run in this lane.
- CLI registry: **30 top-level commands** (`CLI_COMMANDS`,
  `crates/unified/src/wave10.rs:1546`), up from wave-11 research's 18
  (the wave-11 CLI lane landed: repl/studio/news/scanner/completion/
  about/embed/memory/verify/templates; skills/brain/agent/engines are
  dispatched in `main.rs` but not yet in the registry — a small
  registry/help drift the coordinator should close).
- MCP: 179 media tools (`TOOL_NAMES`, `crates/ali-studio/src/mcp.rs:83`)
  + unified/telegram tools as in wave 11 (201 catalogue total then;
  not recounted tool-by-tool here).
- Monitor: **50 capabilities** (28 before wave 11), 34-fault catalog,
  9 taxonomy sections — telegram/skills/engines/agent not yet in the
  taxonomy or catalog (see `docs/audit-wave12.md` M3/M4).

## Per-section inventory: original vs unified today

| Section | Original inventory (evidence) | Unified today (measured) | Breadth ratio | Logic / live parity |
|---|---|---|---|---|
| Gateway (NexaRoute) | 83,628 lines / 62 units / 913 test files; 2 inbound protocols, admin UI, OIDC (wave-11) | 36,035 lines, 351 tests; 3 protocol surfaces, 5 public + ~21 admin endpoints, 5 routing strategies; wave-11 checklist +19 behaviours (cache-correct usage, quota reservation, failover budget, framing hardening…) | protocols 3/2 = **1.5x** | ~92% / ~88% (wave-10 est., not re-based) |
| Orchestration (Matrix) | private, exact count **unknown** | 21,109 lines, 171 tests; 9 role templates, 6 DAG patterns (was 3), 4 join modes, checkpoint/HITL/memory/verifier/eval | **unknown** (no denominator) | ~80–88% |
| Website (MaxRouter) | 8 sites, multi-account, ~105k lines JS | 20,179 lines, 213 tests; same 8 sites, 40 account slots, one-browser CDP; wave-11 fixture checklist 28/28 (was 20/28) | sites 8/8 = **1.0x**; live guest paths 1/8 | logic ~75% / live guest only |
| Media (Ali Studio) | 179 MCP tools | 179/179 dispatchable, 178/179 live-executed (Remotion licence-gated); +10 studio templates, batch queue, native ingest/subtitle/dub, engines crate (FFmpeg proven live, Blender plan-only) | tools **1.0x**, live 0.99x, plus net-new | dispatch 100% |
| News (Afghanistan News) | backend ~14k lines Go + Android app | 14,642 lines, 114 tests, 325 public items (wave-11 count); 34 provinces, OPML, editorial CRUD, fa/ps search, JSON Feed, charset/gzip wire handling; **0 bundled sources**, no Android client | stages ~0.8x est. | ~80–85% |
| Scanner (Mr Scanner) | core 5,809 lines / 42 plugins incl. Android cellular | 11,026 lines, 91 tests; **78 catalogued checks** in 6 categories (wave-11: 62 → 78) | 78/42 = **1.86x nominal** (check ≠ plugin, desktop-only scope; closest to 2x, not like-for-like) | desktop ~85% |
| Telegram (TMA) | no shipped original; spec baseline | 6,189 lines, 45 tests; Bot API methods incl. getUpdates/webhook/ingestion, automation, analytics, Reporting Center; **real Telegram proven: 0** | **N/A** | mock-complete / real 0% |
| Skills (new) | — (no original) | 7,283 registry entries = **48 hand-written** + 7,033 templated variants + 202 engine-driven descriptors (wave-11 honest split) | net-new; variants are presets, **not** 7,283 capabilities of breadth | native variants executed in suite; engine side = owning section's proof |
| Agent brain/training (new) | — | 137,279 native parameters, held-out section accuracy 0.8056, probe 27/30 (wave-11); 120 routing examples, eval route 1.000 on 40 held-out fixture tasks | net-new; synthetic-template scope only | fixture-proven, not live-model-proven |
| Core/console/monitor | — | 30 CLI commands, web console + `/chat/`, `/api/v1/*` screen APIs, one `bugs.jsonl`, 50 monitor capabilities | net-new | monitor mechanism strong; taxonomy lags new sections |

## Honest ratio reading (unchanged verdict, updated numbers)

- **No section is 10x. No section is 2x on a like-for-like
  inventory.** Scanner checks at 1.86x nominal is the nearest, and
  its units differ (catalogued check vs Android-inclusive plugin)
  with a narrower desktop scope, so it must not be quoted as "nearly
  2x the original" without those qualifiers. Gateway protocols 1.5x,
  media/website 1.0x with net-new surface around them.
- Wave 11 moved depth, not breadth ratios: website fixture checklist
  20/28 → 28/28, scanner 62 → 78 checks, gateway +19 checklist
  behaviours, CLI 18 → 30 commands, monitor 28 → 50 capabilities,
  orchestration DAG patterns 3 → 6. That is parity/depth progress
  (M0 in the wave-11 roadmap), not multiplier progress.
- Skills 7,283 must never be quoted as breadth: the honest breadth
  number is 48 hand-written skills + 202 engine descriptors, with
  7,033 executable presets as depth. Same discipline for agent-brain
  parameters (137k parameters ≠ intelligence claim; held-out 0.81 on
  synthetic phrasing is the claim).
- Denominators still missing: Matrix inventory, MaxRouter command
  surface (wave-11 backlog B-0, still open). Telegram live depth is
  still zero — the largest honesty gap. Login-gated website proof
  and real Windows proof remain the M0 blockers (B-1/B-2/B-3).
- The 10x path is still the wave-11 power index (parity + breadth +
  live depth + autonomy + integration + quality + reach, original =
  100, target 1,000) with its M0–M4 gates. Nothing measured in wave
  12 changes the gates; the next countable step is M0 proof items,
  then M1 integrations (website models as gateway providers,
  news → media bulletin, news → Telegram, HITL via Telegram), each
  live-proven before it counts.
