# rust-anything on MaxRouter (2026-12-21)

Tool: rust-anything 6.3.0 at `~/workspace/toolchains/npm/node_modules/.bin/rust-anything`.
Source (read-only, git status clean before and after): `~/workspace/projects/repo-unification-review/maxrouter`.

## Commands run

```sh
rust-anything --help
rust-anything analyze --help
rust-anything --version
rust-anything analyze <maxrouter> -o parity/maxrouter/analyze.md
rust-anything analyze --whole-app <maxrouter> -o parity/maxrouter/analyze-whole-app.md
rust-anything analyze --json --detail summary <maxrouter> -o parity/maxrouter/analyze-summary.json
rust-anything profile --help        # not run: needs a real workload command
rust-anything obligations --json --detail summary <maxrouter> > parity/maxrouter/obligations-summary.json
```

`profile`/`worth-it`/`go` were deliberately not run: they execute a workload
(browser automation, sign-in state, network) — wrong tool for a parity port
and not read-only. Each analyze run took ~1–3 s.

## Findings

- 1 package, 79 source files, 38,321 lines, 152 test files, grouped into
  10 units: 5 ready, 4 caution, 1 blocked (`scripts/`, dynamic code).
- Port order (import waves): wave 0 `src/core/` (37 lines, readiness 84,
  the only "start here" pick); wave 1 `src/browser/` + `src/doctor.mjs`
  tangled as one piece — 31,456 lines, readiness 0, caution (import cycle,
  duplicate export `sanitizedBugRecord`, 54/442 exports cannot cross a
  napi-rs bridge, 219 regex + 204 string-slicing risk sites); wave 2
  `bin/` (2,130), `index.mjs` (336), `integrations/deepseek-harness/`
  (1,266), `scripts/` (2,476, blocked), `src/config.ts` (45); wave 3
  `opencode.mjs` (20), `opencode2.mjs` (545); wave 4 `src/plugin.ts` (10).
- Public API: 19 exports, 9 bridgeable as declared, 10 not (async class
  `BrowserHarness`, console printing, `process.versions`, callbacks,
  `instanceof`, opaque types).
- Dependencies: `playwright-core` → chromiumoxide (partial, CDP page API
  differs); no known crate for `@modelcontextprotocol/sdk`,
  `@deepseek-ai/dsh-llm`, `@deepseek-ai/schemastery`.
- Whole-app shape misclassified as "server" (one `createServer` in
  `src/browser/confirmation.mjs`); entry points are really 6 CLI bins +
  inspect/acceptance scripts. Its D1–D8 decisions are still a useful
  checklist (error-text exactness, blocked scripts, dependency crates,
  port the browser tangle as one piece).
- Obligations inventory: 1,165 exports (partial), 17 env vars, 1,549
  error paths; commands/flags/routes not enumerable by its detectors
  (0 found, unknown completeness) — so it cannot serve as the CLI parity
  checklist by itself.

## Assessment

Useful as a fast static map and risk checklist: unit waves, the
browser/doctor cycle, duplicate export, regex/string-offset risk counts,
and dependency gaps are all real and actionable for ordering the native
port. Limited for this project: its model is incremental napi-rs bridging
of pure functions, while the unified tool is a native whole-app port; the
core 31k-line browser unit gets readiness 0 and no decomposition, which is
exactly where the work is. `record`/`diff`/`gate` could still pin pure
helpers (parsers, selectors, sanitizers) function-by-function if a lane
wants recorded-case parity for those.
