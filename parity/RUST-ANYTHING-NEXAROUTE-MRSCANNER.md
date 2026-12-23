# rust-anything lane: NexaRoute (Go) + mr-scanner (Kotlin)

Date: 2026-12-21. Tool: `rust-anything 6.3.0`
(`~/workspace/toolchains/npm/node_modules/.bin/rust-anything`).
Read-only on both source repos (verified `git status --porcelain` clean at the
end; see the `.test` binary warning below). No cargo builds.

## Exact commands run

```bash
BIN=~/workspace/toolchains/npm/node_modules/.bin/rust-anything
OUT=~/workspace/projects/unified-rust/parity

$BIN --help
$BIN --version                     # rust-anything 6.3.0
$BIN analyze --help
$BIN profile --help
$BIN explain status                # per-language support matrix

# mr-scanner (Kotlin) — analyze supported, profile refused
$BIN analyze --lang kotlin    -o $OUT/mr-scanner-analyze.md   ~/workspace/projects/repo-unification-review/mr-scanner
$BIN analyze --lang kotlin --json -o $OUT/mr-scanner-analyze.json ~/workspace/projects/repo-unification-review/mr-scanner
$BIN profile --lang kotlin ~/workspace/projects/repo-unification-review/mr-scanner -- true   # exit 2, refused

# NexaRoute (Go) — analyze + profile (go not on PATH; toolchain go1.25.5)
$BIN analyze --lang go        -o $OUT/nexaroute-analyze.md    ~/workspace/projects/repo-unification-review/nexaroute
$BIN analyze --lang go --json -o $OUT/nexaroute-analyze.json  ~/workspace/projects/repo-unification-review/nexaroute

export PATH="$HOME/workspace/toolchains/go/bin:$PATH"
export GOCACHE=/tmp/nexa-gocache GOPATH=/tmp/nexa-gopath
$BIN profile --lang go ~/workspace/projects/repo-unification-review/nexaroute -- \
  go test -run '^$' -bench . ./internal/feature/     # OK, saved to nexaroute-profile-feature.txt
$BIN profile --lang go ~/workspace/projects/repo-unification-review/nexaroute -- \
  go test -run '^$' -bench . ./internal/guardrail/   # workload FAILS in original, see below
# (first attempt with two packages failed: profile injects -cpuprofile,
#  "cannot use -cpuprofile flag with multiple packages" — one package per run)
```

Outputs in this folder: `nexaroute-analyze.{md,json}`,
`mr-scanner-analyze.{md,json}`, `nexaroute-profile-feature.txt`,
`nexaroute-profile-guardrail.txt`, `nexaroute-profile.txt` (the failed
two-package attempt), `mr-scanner-profile.txt` (the Kotlin refusal).

Timings: mr-scanner analyze 0.7 s; NexaRoute analyze ~13 s CPU each (md and
json). Feature profile 1m49 wall cold (Go compile into /tmp cache; the bench
itself was 8.9 s), guardrail profile 3.3 s warm.

## NexaRoute (Go): 62 units, 83,628 source LOC, 913 test files

299 source files, 0 parse errors, 5 ready / 57 caution / 0 blocked.
Bridge type for every unit: `cgo` (irrelevant for a native rewrite; we are
not bridging back into Go).

Tool's "start here" order (runtime wave + priority):

1. `internal/authz/` — 80 LOC, readiness 100, leaf, 30 test files import it.
2. `internal/guardrail/` — 92 LOC, readiness 81, leaf (regex PII/injection scan).
3. `internal/retrysafety/` — 142 LOC, readiness 89, leaf (7/12 exports unbridgeable).
4. `internal/feature/` — 757 LOC, readiness 35, leaf (request feature extractor).
5. `internal/taskprofile/` — 708 LOC, readiness 70, depends on feature.
6. `internal/taskintel/` — 136 LOC, readiness 99, depends on taskprofile.

Full wave order (wave = full import depth; readiness in the JSON/MD):

- Wave 0 leaves: authz, retrysafety, guardrail, core, desktop,
  decision/providerstate, budget, video/audio, egress, video/composer,
  logging, telemetry, cache, usage, feature, video/tts, autopilot, video,
  events, health, scorecards, controlplane, compat (2,814), secrets (2,000),
  securitystore (1,903).
- Wave 1: taskprofile, video/agent, decision/remote, sharedstate,
  video/render, video/cost, video/storage, cmd/videogen, translate,
  video/queue, eval (1,672), protocol/canonical (4,546).
- Wave 2: taskintel, breakersync, qualitygate, config (3,724; 313 test files
  import it — port early despite wave 2, everything sits on it),
  nexaflow (7,978), video/orchestrator, video/providers.
- Wave 3: virtualkeys, transport, pricing, video/api, decision (1,991),
  providers (3,401).
- Wave 4: evallive, video/runtime, decision/jev, decision/policy,
  providers/livecanary, router.
- Wave 5: policysim, route, probe.
- Wave 6: privacyaudit, httpapi (18,173 LOC — the single biggest unit).
- Wave 7: cmd/gateway (8,710 LOC — last, it wires everything).

Scope warning for the unified tool: httpapi + cmd/gateway + nexaflow +
canonical + config + providers ≈ 44k of the 83.6k LOC. The video/*,
nexaflow, eval/evallive, autopilot, scorecards, controlplane units are in
the plan because analyze covers the whole repo; whether they are in the
unified gateway scope is a product decision the tool does not make.

Dependency mapping is thin (stdlib-heavy repo): pgx → sqlx/tokio-postgres
(good), go-redis → redis (good); go-oidc, bbolt, oauth2 listed "unknown"
(they do have Rust equivalents — openidconnect, redb/sled, oauth2 — the
tool's table just lacks them).

### Profile results (feature + guardrail)

`internal/feature` benches: TinyChat 16,554 ns/op, Coding 46,937,
ToolHeavy 39,893, ScanLimit 2,129,801 ns/op. Profile: `Extract`
(extractor.go:33) 81% inclusive, `analyzeLexical` 26%, `containsAny` 16%.
But self-time in repo code is only ~4% of the 3,420 ms sampled — most time
is Go stdlib string work under those calls, so the printed "5.34x ceiling"
for Extract is an inclusive-time Amdahl number, not a realistic port gain.

`internal/guardrail`: `BenchmarkScanCleanBody` = 2,999,994 ns/op (~3 ms,
225 B/op, 1 alloc) for a ~1.9 KB clean body — six regexes over every
data-plane body is by far the hottest per-request cost found in this lane,
hotter than feature extraction on normal bodies. Port/optimise this first
if guardrails are on. Also: `BenchmarkScanBodyWithFindings` FAILS in the
original today — it expects 3 findings, `Scan` returns 4
(`pii_email, pii_phone, pii_credit_card, prompt_injection`): the phone
pattern `\b(?:\+?\d[\d .()-]{8,}\d)\b` also matches the card number.
Either the bench is stale or phone detection over-matches; parity work
must decide which behaviour is intended before copying it.

## mr-scanner (Kotlin): 18 units, 5,809 source LOC, 11 test files

46 source files in 3 packages (app, cli, core), 11 ready / 5 caution /
2 blocked, 3 parse errors. Bridge type: JNI (again, not needed for a
native section; and see exports caveat below).

- Blocked (Android platform, no Rust equivalent): `app/.../omega/` (879 LOC,
  includes merged service/ + work/) and `app/.../omega/network/` (134 LOC).
  For the unified desktop tool this is the Android shell — exclude it, port
  core + cli. If an Android build is ever wanted, it stays Kotlin over a
  Rust core via JNI.
- Wave 0: core/metrics (23, ready), core/settings (77, ready),
  core/fingerprint (389, ready), core/apkanalyzer (486, caution).
- Wave 1: core/network (2,352 LOC, readiness 0, caution — the big one;
  plugin/ merged into it, and the parse error in `core/plugin/Types.kt`
  is attributed here).
- Wave 2: core/model, core/update, core/intelligence, core/eventbus (all ready).
- Wave 3: core/security (ready), core/db (372, ready).
- Wave 4: core/export (ready, readiness 100).
- Wave 5: core/scheduler (404, caution; parse errors in
  `PluginDagExecutor.kt` and `ScanEngine.kt` — results partial).
- Wave 6–7: core/cli (ready), core/cli/commands (352, caution).
- Wave 8: cli main (46, caution).

Suggested port order for `crates/scanner`: metrics → settings → fingerprint
→ apkanalyzer → model/update/intelligence/eventbus → security → db →
export → network (largest, do after the model/db types exist) → scheduler
→ cli/commands → cli main. App shell excluded.

Dependencies: android/androidx = platform (none), okhttp3 = unknown in the
tool's table (reqwest/ureq in practice), kotlinx.coroutines → tokio/rayon
(partial), kotlinx.serialization → serde (good).

Profile: refused for Kotlin — "`profile` does not run Kotlin workloads
yet; use JFR (`jfr print --stack-depth 256`)". Per `explain status`,
Kotlin unit ports are fixture-tested only, not verified on a real project
(Go is verified on real code). Kotlin analyze still worked fine here.

## Honest usefulness

Useful:
- Fast, complete inventory + import-wave order + per-unit LOC/readiness/
  risks with file:line samples, in MD and schema'd JSON
  (`rust-anything/analyze@1`) that parity checklists can be generated from.
- Correctly identified the Android shell as blocked and the leaf-first
  order in both repos; NexaRoute start-here six are sensible first ports.
- Go profile runs real benches and found real hot spots (guardrail ~3 ms,
  feature ScanLimit 2.13 ms) — and incidentally exposed the failing
  guardrail bench in the original.

Weak / misleading:
- Readiness scores are noisy: Go pointers are counted as "pointers and
  manual memory" (997 hits in httpapi), crushing readiness to 0 for most
  large Go units. Treat readiness as a risk-density hint, not a grade.
- Kotlin: almost every unit reports `exports 0 / bridgeable 0` (class-based
  code), and "start here" is empty ("No unit is a safe first port yet")
  despite 11 ready units. The bridge/record/diff loop is therefore largely
  unusable for mr-scanner; parity must come from its 11 test files and
  hand-written cases, with analyze used only as a map.
- Dependency → crate table has gaps (oidc, bbolt, oauth2, okhttp unknown).
- Profile: one Go package per run; leaves a `<pkg>.test` binary in the
  repo root (removed after each run here — check `git status` after any
  profile run); ceiling numbers are inclusive-time and overstate gains.
- Analyze has no notion of product scope: it plans video/nexaflow/eval
  for NexaRoute and the Android app for mr-scanner alike. Cutting scope
  for the unified tool is our decision, not the tool's.

Bottom line: use analyze (MD+JSON) as the port map and checklist source
for both, use Go profile selectively on bench-covered leaf packages
(authz has no bench; guardrail/feature done), and do not rely on its
readiness scores, Kotlin bridge loop, or profile ceilings.
