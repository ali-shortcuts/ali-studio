# Frontend — wave 16 (lane K)

English-only, LTR, zero CDN/external requests, v0.1, local only.
Owned surfaces changed: `webchat/**`, this file,
`evidence/wave16-frontend/**`. No `crates/` edits (read-only route
verification), no cargo, no GitHub, no dist/report.

## Headline: real backend routes that no screen called are now wired

Verified read-only against `crates/unified/src/main.rs`
(`ADMIN_ROUTES` registry + dispatch), `wave11_api.rs`,
`wave11_cli.rs`, `crates/core/src/monitor_issues.rs`,
`crates/gateway/src/ledger.rs`, `crates/media/src/studio_request.rs`.
Every one of the 39 registered endpoints in `logic.js` `ENDPOINTS`
exists in the backend (the wave-16 logic test greps the route tables);
none is `assumed`. No dead buttons: each new control calls its route
and shows the result or an honest error/token state.

| Screen | New surface | Route(s) |
|---|---|---|
| Console | Standard tabs **Overview / Live & breakers / System** (tablist, roving tabindex, Arrow/Home/End, `aria-selected/controls`, tabpanels; Live/System lazy-load on first open, own Refresh) | — |
| Console → Live | stat cards, requests-by-route, circuit-breaker table (closed=ok, open=bad — breaker semantics, not generic status), monitor tail | `GET /admin/live`, `GET /admin/circuit-breaker`, `GET /admin/monitor/tail?limit=20` |
| Console → System | media engines (FFmpeg/Blender present/missing + capability execution labels), agent training pack (honest label shown), configuration summary + errors/warnings (secrets stay redacted; no config dump), browser companion state | `GET /admin/engines`, `GET /admin/agent/summary`, `GET /admin/config`, `GET /admin/companion` |
| Console → Overview | monitor-issue **triage select** per issue (open/resolved/ignored/snoozed; failure reverts + error toast) | `POST /admin/monitor/issues/status` |
| Video Studio | **Plan a video from a request** card: plain-words request + output path, Plan only / Plan & queue render, decisions-with-reasons table, preflight errors/warnings, queued job id | `POST /admin/studio/plan`, `POST /admin/studio/plan/enqueue` |
| Skills | **Details** button per card → inline detail card (execution, executable here, tested, tags, MCP tool; Close returns focus) | `GET /admin/skills/{id}` |

## Real display bugs fixed (found by reading backend shapes)

- **Monitor issues showed the fingerprint hash as the title** — real
  `MonitorIssue` rows have no `title`; the label is now
  `signature` (+ section, regressed flag, open/resolved/ignored/
  snoozed/regressed counts, truncated-scan note).
- **Ledger Tokens/Cost were always "—"** — real `Aggregate` rows carry
  `key`, split token counts and `cost_micros`; tokens are now summed,
  cost rendered in currency units with "(+N unpriced)" honesty, plus
  an Errors column and the `available:false` reason.
- Console subtitle no longer claims read-only (triage writes the
  monitor sidecar, and says so).

## Accessibility

Tabs follow the standard pattern (above); triage selects are labelled
per issue; plan form fields labelled, result `aria-live`; skill detail
`aria-live`, focus moves to Close and returns to the opener; touch
targets for tab buttons join the 44 px coarse-pointer rule;
`prefers-reduced-motion` already disables the tab-pane animation.
A11y audit PASS at 1440/390/320 px × 8 sections (names, labels,
≥24 px targets, no overflow, visible focus); visible controls
12–33 per section/viewport.

## Asset sizes (4 embedded files)

| | Before raw | After raw | After gzip -9 |
|---|---:|---:|---:|
| index.html | 13,951 | 13,951 | 4,105 |
| style.css | 39,634 | 40,721 | 9,516 |
| logic.js | 44,656 | 50,954 | 15,859 |
| app.js | 118,284 | 139,947 | 33,814 |
| **Total** | **216,525** | **245,573** | **63,294** |

+29,048 raw (+13.4%) buys three Console tabs, triage, the studio
planner and skill detail. Still unminified for maintainability.

## Evidence (`evidence/wave16-frontend/`)

Real headless Chromium (cached Playwright build) against the real
assets + `mock_gateway.py` (sample data in real backend shapes,
labelled mock; note `/tmp` tmpfs was full from parallel lanes, so
Chromium ran with a short workspace `TMPDIR`):

- `node test_logic_wave16.js` — **146 checks PASS** (registry methods/
  paths, every route present in backend sources, issue/ledger/plan/
  skill-detail normalizers, English-only, zero external, no
  three-number versions). Wave-15 logic test now fails by design: it
  asserted `skillDetail` must not exist; that route exists now.
- `node audit_wave16.js <base>` — **31 checks PASS**: 3 tabs, lazy
  loading proven by request counting, signature label, ledger values,
  triage POST body, Arrow/Home/End tab keyboard + focus, breaker
  colors, engines/agent/config/companion cards, plan validation +
  decisions, non-mp4 enqueue blocked, enqueue POST, skill detail +
  focus return, zero external requests, no page errors.
- `node audit_a11y.js` / `node audit_interactions.js` — PASS
  (15 interaction checks, incl. page cache and zero external).
- **23 screenshots**: 8 sections, streamed chat, scanner result,
  light chat/news, settings, mobile chat/pipeline/news/scanner/
  console-tabs, 320 px chat, plus new `19-console-live-tab`,
  `20-console-system-tab`, `21-studio-plan-queued`, `22-skill-detail`.
  No page errors. (Two shots were retaken with a longer settle wait:
  the panel fade-in can be captured mid-animation.)

Reproduce: `python3 mock_gateway.py 18842 &` then run the audits
against `http://127.0.0.1:18842`; screenshots:
`node screenshot.js http://127.0.0.1:18842 . data`.

## Unproven

- Wave-16 assets served by a rebuilt binary (assets are embedded;
  no cargo in this lane) and every new route against the real
  backend with a real admin token — mock shapes were copied from
  the Rust sources, not observed live.
- Real Windows browser rendering; populated real stores (ledger,
  monitor, queue) at scale.
- Backend routes still not surfaced in webchat (deliberately):
  token rotation, companion open/list commands, `/metrics`,
  virtual keys — sensitive or operator-only; adding them needs a
  product decision, not just a button.
