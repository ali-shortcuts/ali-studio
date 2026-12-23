# Audit wave 12 — lane 9: adversarial audit + monitor cycle + 10x research

Scope: read-only audit, local only, v0.1, no GitHub. This lane owns only
this file, `docs/research-wave12/**`, and `tests-live/wave12-*.sh`.
No source, dist, or BUILD-REPORT-FA.md was edited. No heavy build was
run (memory tight); evidence is light greps, the English gate, and the
three new harness scripts. Other wave-12 lanes were editing during
this audit (media/agent-brain line counts moved mid-audit), so
file:line values are as read on 2026-12-22 and must be re-verified at
integration.

Harnesses (report-only by default, `--strict` exits 1 on any GAP):

- `tests-live/wave12-audit-gates.sh` — 6 GAPs at audit time.
- `tests-live/wave12-monitor-faults.sh` — 8 GAPs at audit time;
  `WAVE12_CARGO=1` also runs the real `monitor_faults` suite.
- `tests-live/wave12-counts.sh` — recounts the 10x table inputs.

**Headline:** the shipped surfaces that the gates actually scan are
clean (English gate PASS on source *and* on dist), and the monitor's
50-capability registry is real and unique. The residual risk is in
surfaces the gates do not scan (companion extension, ali-studio
binary), in monitor taxonomy that never grew past the original nine
sections (every telegram/skills/engines/agent CLI event is a taxonomy
violation or unmonitored), and in secret-redaction shapes outside the
monitor (wave-11 L2, still open). Nothing Critical; two Mediums are
user-visible rule breaks (English-only, two-number version).

## Findings by severity

### Medium

**M1. Companion extension is a fa-first user-facing surface outside
the English gate.** `companion/popup.js:5-28` carries a full Persian
UI table, `companion/popup.js:55` defaults `lang = "fa"`,
`companion/popup.html:2` is `<html lang="fa" dir="rtl">`, and
`companion/background.js:100` embeds Persian login labels as
classification data. The extension is not in dist (tarball listing
checked: README, install/uninstall, binary, webchat only) and not in
`scripts/english-gate.py` SOURCE_SURFACES, so both gates pass while a
user who installs the extension sees a Persian-first product. That
contradicts the owner rule (shipped product fully English) unless Ali
explicitly exempts the companion. Fix options for the coordinator:
(a) English-only popup (keep the two background.js classification
labels only if Ali accepts them as data, encoded like
`encoded_text`), or (b) record a written exemption and add companion
to the gate with that exemption named. Do not leave it unscanned and
undecided. Related minor: `companion/popup.js:82` repopulates the
stored pairing token into the password input, despite the file header
claiming it is "never displayed back in plain text" — the value is in
the DOM and readable by any popup-context script.

**M2. ali-studio prints/serves the three-number Cargo version.**
`crates/ali-studio/src/lib.rs:119` sets
`VERSION = env!("CARGO_PKG_VERSION")` = `0.1.0`, and it is
user-visible at `crates/ali-studio/src/main.rs:210` (usage banner,
which then also says `(v0.1)`), `:610` (doctor), `:626` (`version`
command), `crates/ali-studio/src/mcp.rs:4438` (MCP `serverInfo`),
`crates/media/src/catalog.rs:277,312` (media catalogue JSON),
`crates/ali-studio/src/archive.rs:1034` (`created_by`),
`crates/ali-studio/src/doctor.rs:197`, `crates/ali-studio/src/crash.rs:26`.
The unified binary scrubs this in some doctor paths
(`scrub_versions`, `crates/unified/src/main.rs:2623`) but the
ali-studio binary and the catalogue JSON do not. This breaks the
permanent two-number rule. Fix: `VERSION = "0.1"` (or `"v0.1"`) as a
literal, keep the Cargo package version internal and unsurfaced,
exactly as `crates/skills/src/lib.rs:44` and
`crates/unified/src/mcp_hygiene.rs:81` already do.

**M3. Monitor taxonomy never grew: telegram + new sections are
violations or invisible.** `Section::ALL` is still the original nine
(`crates/core/src/bug_monitor.rs:166-170`); telegram is
`Section::Custom("telegram")` at `crates/unified/src/main.rs:329`,
`crates/unified/src/wave10.rs:49`, `crates/unified/src/wave11_api.rs:89`,
`crates/telegram/src/model.rs:449`. The summary counts every Custom
event as a taxonomy violation (`bug_monitor.rs:3471-3477`), and
Custom's expected kinds are only Error/Monitor/Heartbeat/Lifecycle
(`bug_monitor.rs:216`) while telegram emits `EventKind::Tool`. So a
healthy telegram run makes the monitor report itself unhealthy —
the exact false-alarm shape the monitor cycle is meant to eliminate.
Same class, smaller: `cli_skills` (Core/Discovery, `main.rs:353`),
`cli_agent` (Orchestration/Discovery, `main.rs:357`),
`cli_engines` (Media/Discovery, `main.rs:359`),
`cli_models`/`cli_providers` (Gateway/Discovery, `main.rs:306,310`),
`cli_completion`/`cli_about` (Core/Discovery, `main.rs:343,345`),
`cli_templates` (Orchestration/Discovery, `main.rs:351`) all use
`EventKind::Discovery`, which none of those sections' `expected_kinds`
lists (`bug_monitor.rs:177-217`). And `repl` is not monitored at all
(`main.rs:337`, bare `wave10::repl_cli(...)` with no `run_monitored`
wrapper) — the most agent-like CLI surface has no start/finish/error
pair. Fix: promote Telegram to a first-class `Section` (with Tool +
its own kinds), add Discovery to the sections that emit it (or change
the emitters), wrap `repl`, and extend `Section::ALL` +
`sections_missing` so telegram/skills/engines/agent blind spots are
visible instead of silently absent.

**M4. Fault catalog has no ground truth for the new sections.**
`fault_catalog()` is 34 faults across the original nine sections
(`crates/core/src/monitor_faults.rs:129-168`); telegram, skills,
engines, and agent-brain/training have zero injected faults, so the
monitor cycle cannot detect a classification/grouping regression in
the sections added in waves 10-11. The 50-capability claim is
therefore mechanism-complete but section-incomplete. Fix: add at
least telegram (flood `retry_after`, webhook secret mismatch, Bot API
401/409), skills (descriptor-only refusal, engine-refused), engines
(engine missing, timeout kill, licence-class refusal), and agent
(brain weights checksum failure, ask-first gate) faults, with
expected category/confidence/retryable, and re-run the cycle.

### Low

**L1. Bare telegram bot token leaks through monitor free text
(wave-11 L2, still open).** `looks_like_secret`
(`crates/core/src/bug_monitor.rs:1603-1670`) has no
`<digits>:<35-char>` shape, and its long-token rule explicitly
exempts any token containing `-` (`bug_monitor.rs:1663`), which a
real bot token usually does. A token pasted into a cause detail,
next-step, or operation therefore survives `redact_text`. The
telegram crate's own `redact_token_like` covers its errors; anything
else recording free text does not. Same exemption weakens generic
hyphenated opaque tokens (≥32 chars). Fix: add the telegram shape
(and `bot<digits>:...` URL segment), and replace the blanket `-`
exemption with a segment-aware entropy check so model names still
survive but hyphenated credentials do not.

**L2. Redaction outside the monitor is still weaker (wave-11 L2).**
`scrub_url` keeps the URL path (`crates/unified/src/main.rs:2535-2561`),
so `https://api.telegram.org/bot<token>/getMe` or `/reset/<token>`
survives `/admin/config` and `config show`; `redact()` in the same
file does not scrub non-URL strings at all (`Bearer ...`,
`token=...` under an innocent key). Gateway `sanitize_message`
(`crates/gateway/src/errors.rs:300-325`) covers only
bearer/sk-/api_key markers — `token=`, `password`, cookies, `ghp_…`,
and URL query strings in upstream error text reach the client. Fix:
reuse the monitor's `redact_text` in both places; scrub URL paths
the way the monitor already does (`bug_monitor.rs:1548-1574`).

**L3. Token in argv.** `ali-studio mcp-http [--token TOKEN]`
(`crates/ali-studio/src/main.rs:414,6780`) puts the bearer token in
the process list and shell history, and prints it once
(`main.rs:6785`, intentional for paste-into-client). The generated
default is fine; the `--token` input path should be env/file/stdin
only, matching the telegram token rule (env only) elsewhere.

**L4. README English-gate claim is stale (false alarm, opposite
direction).** `README.md:227` says the artifact gate "currently
FAILS" on compiled-in fa/ps tables and the Vazirmatn font. Re-run
this audit: `python3 scripts/english-gate.py --source` → PASS 0
findings; `--dist dist` → PASS 0 findings (66 s). The encoded-text
tables resolved the artifact failure; the README now understates the
product and will mislead the next release check. Fix the row (and
note the cluster-threshold + encoded-data qualifiers from wave-11
L4, which still apply). Caveat: dist binaries predate current
wave-12 source edits, so re-run `--dist` on the rebuilt packages at
integration before claiming the new build passes.

**L5. Child-process environment inheritance is inconsistent.**
Engines (`crates/engines/src/runner.rs:190`) and ali-studio plugins
(`crates/ali-studio/src/plugins.rs:415`) correctly `env_clear()` with
an allowlist. Media subprocess paths
(`crates/media/src/native.rs:180`, `ingest.rs`, `studio_render.rs`,
`studio_tts.rs`) and the browser spawn
(`crates/website/src/one_browser.rs:1694`) inherit the full
environment, including provider API keys and
`UNIFIED_TELEGRAM_BOT_TOKEN` if set. ffmpeg/yt-dlp/browser do not
need those secrets. Fix: same allowlist pattern everywhere a child
is spawned; the admin token is already bridged in memory only
(`main.rs:634-640`, verified good) — extend that discipline to
provider/telegram secrets.

**L6. Wave-11 Mediums recheck (spot, not full re-audit).** Fixed:
companion `visible_text` char-boundary panic
(`crates/website/src/companion_server.rs:174-178`, though the
duplicated `if` at :174-175 should be cleaned). Still open as read:
telegram `read_to_end` unbounded + `dechunk` byte-slice panic
(`crates/telegram/src/bot_api.rs:197,215`; same dechunk shape
`crates/core/src/lib.rs:450`, `crates/gateway/src/tls.rs:2287`);
media tool-arg executable paths (`crates/media/src/native.rs:136`,
`crates/media/src/ingest.rs:29`) and unbounded subprocess drain /
no ffmpeg timeout (`native.rs:200,207` and `run_timeout` callers).
These were wave-11 M3/M4/M5; they remain the coordinator's queue,
restated here only so wave 12 does not lose them.

## Verified good

- English gate: `--source` PASS, `--dist dist` PASS (see L4 caveat).
  Arabic-script in `crates/*/src` is confined to `#[cfg(test)]`
  fixtures (checked mechanically); shipped fa/ps processing tables
  are encoded (`crates/core/src/encoded_text.rs`), which is a
  conscious owner-rule interpretation, flagged in wave 11 and still
  Ali's call in spirit.
- Version: unified binary, webchat, installer, NSIS, companion
  manifest (`"version":"0.1"`), MCP serverInfo, scanner export,
  skills/agent-training constants are all two-number `v0.1`/`0.1`.
  No three-number version on shipped text surfaces (harness check 4).
  The only leak is ali-studio (M2).
- Monitor registry: 50 capabilities, unique, 28 before wave 11
  (`crates/core/src/monitor_faults.rs:44-104`), counted mechanically
  by the harness; fault catalog 34 faults / 9 sections as claimed.
- Secrets: no real-looking secret material in the tree outside
  synthetic test canaries (grep for sk-/ghp_/AKIA/PEM shapes);
  admin token bridged in memory, never via environment; telegram
  token env-only and never printed; webchat admin/virtual keys in
  `sessionStorage` only (`webchat/app.js:4-5,95-97`); config secret
  hygiene errors on raw secrets in providers/top-level
  (`main.rs:2389-2520` region).

## Unproven here

No build or test suite was run (light audit by instruction), so test
counts are `#[test]` attribute counts, not green counts. Windows
install/run, signed-in website chat, Duck.ai on Ali's network, real
Telegram, and the rebuilt dist packages remain unproven, as already
labelled. The new `/api/v1/*`, skills, engines, and agent surfaces
were audited only for monitor/version/secret shape, not full
correctness.

## Suggested fix order for the coordinator

1. M3+M4 monitor taxonomy + fault catalog for telegram/skills/
   engines/agent, wrap `repl` (one core change, removes false
   taxonomy alarms and blind spots).
2. M2 ali-studio `VERSION = "0.1"` literal (one line + catalogue).
3. M1 companion English-only decision from Ali, then gate it.
4. L1+L2 unify redaction on the monitor redactor; telegram shape.
5. L3/L5 token argv + child env allowlist; L4 README row.
6. Wave-11 M3/M4/M5 remainder (media subprocess, dechunk/read caps).
