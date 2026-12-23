# REA inspection — MaxRouter (2026-12-21)

Tool: `~/workspace/toolchains/npm/node_modules/.bin/rea` and `rea-agents`
(both symlinks to `../rea-agents/scripts/rea.mjs`, identical).
`--help` header: `rea@7.2.0 — Reverse engineer anything from your terminal or agent.`
`--version` (both): `7.2.0`. No setup/registration run; direct CLI only.

## Commands run
1. `rea --help`, `rea --version`, `rea-agents --help`, `rea-agents --version`
2. `rea analyze-javascript-application --help`
3. Full-tree attempt (timed out at 110s, exit 124, cancelled cleanly):
   `rea analyze-javascript-application ~/workspace/projects/repo-unification-review/maxrouter --artifact-format directory --semantic-analysis structure-only --detail summary --evidence_output .../maxrouter-evidence.json --format json`
   → it inventoried 3,629 relevant files (includes node_modules/test) — too heavy whole-tree.
4. Scoped run (exit 0, ~54s):
   same as above plus
   `--source-path src/browser/sites.mjs --source-path src/browser/arena-driver.mjs --source-path src/browser/deepseek-driver.mjs --source-path src/browser/runtime.mjs --source-path src/browser/provider.mjs`
5. `--help` only for: `analyze-web-bundle`, `inspect-web-page`,
   `capture-browser-scenario`, `export-web-scripts`,
   `compare-static-and-observed-endpoints` (no live site touched).

## Outputs (this directory)
- `maxrouter-summary.json` (13K) — summary view
- `maxrouter-evidence.json` (53M!) — complete Evidence bundle; heavy, delete candidate once consumed
- `maxrouter-summary.stderr` — progress phases

## Findings (scoped run)
- parsed_javascript_files: 5, parse_failures: 0, visited_ast_nodes: 67,569,
  text_bytes_read: 697,245, findings: 55, modules: 0
- relevant_files inventoried: 3,629; unselected: 3,624 (relationships through them = unknown)
- Electron facts all 0 (expected: MaxRouter is a plugin, not Electron)
- Coverage partial; 35,328 semantic unknowns, 3,624 application unknowns;
  structure-only = no semantic IR/graph/traces. Static only, nothing executed.
- Artifact sha256: deee97f3c5749147499c3deb6099c33a681360c638380baf91704c58010f9a27
- Evidence id: ev_6f768084b7852a194e8c36b00a28896cb982bb3d08a9f8756c08bfac0d18f3e2

## Honest usefulness for site-driver / website inspection
- Local JS analysis: works, but heavy and generic. For our own readable
  MaxRouter source it adds little over grep/AST tools: 53M evidence for 5 files,
  huge unknown counts, no selector/DOM-driver-specific extraction.
  Best use: parity/audit evidence bundle, endpoint/env/config extraction
  candidates, comparing versions (`compare-application-versions`,
  `compare-javascript-export-shapes`, `compare-source-to-bundle`).
- Website inspection (not run live here): genuinely relevant surface exists —
  `inspect-web-page` / `analyze-web-bundle` via loopback CDP endpoint+targetId
  (`list-browser-targets`), `capture-browser-scenario` (bounded Playwright),
  `export-web-scripts` → feed retained site scripts back into
  `analyze-javascript-application`, `compare-static-and-observed-endpoints`
  (static vs HAR), `inspect-web-event-listeners`, `observe-web-session/execution`,
  `capture-web-screenshot`. That pipeline could help map a chat site's bundle/
  endpoints/listeners when (re)mapping a driver — as passive evidence, not as a
  replacement for reviewed selector mapping or live proof. Needs a CDP browser
  we control; signed-in site use remains subject to MaxRouter policy.
- Verdict: keep as occasional audit/mapping aid; do not put in the Rust port's
  critical path, and always scope `--source-path` + structure-only, or exclude
  node_modules first, to keep it light.
