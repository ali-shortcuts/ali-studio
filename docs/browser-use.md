# Browser Use (native, wave 17+)

Native Rust browser-use inside `crates/website`
(`src/browser_use.rs`): a plan -> act -> observe -> verify loop
over the **one already-open browser**, built on the crate's
existing native CDP client, one-browser tab rules, accessibility
snapshot, and unified monitor events. No JS runtime, no
Playwright, no second browser, no sign-in automation, no CAPTCHA
solving, no cookie/storage access.

## Licence map (clean-room)

Only architecture *patterns* were taken from public material. No
code, prompts, selectors, or documentation text were copied from
any source below. This crate stays MIT OR Apache-2.0.

| Source | Licence | What was used | What was NOT used |
| --- | --- | --- | --- |
| Skyvern | AGPL-3.0 (incompatible with MIT OR Apache-2.0 embedding) | Pattern only: screenshot + interactive-element list per step; planner / agent / validator separation; verify-after-act | Any Skyvern code, prompts, workflow model, or cloud/CAPTCHA features |
| browser-use | MIT | Pattern: CDP DOM + accessibility fusion into an indexed element list; fixed action vocabulary; step history | Any browser-use code or prompts (this is an independent Rust implementation) |
| Playwright MCP | Apache-2.0 | Pattern: accessibility snapshot with stable refs; act/observe separation | Any Playwright/MCP code |
| Stagehand | MIT | Pattern: act / observe / extract separation, deterministic + model hybrid | Any Stagehand code |
| OpenAI computer-use documentation | Proprietary docs | Pattern only, from public docs: fixed action vocabulary in viewport coordinates, screenshot after each action, `pending_safety_checks` requiring human acknowledgement | Any OpenAI code, SDK, model, or documentation text; no OpenAI API is called |

## Architecture

- **Perception** (`Perception`): one fused observation per step —
  screenshot (metadata + digest for the timeline; image bytes only
  for the planner, never serialized into monitor/log output),
  accessibility tree (`Accessibility.getFullAXTree` via
  `crate::snapshot`), and a bounded DOM snapshot (geometry,
  tag/type, href, visibility, editable/enabled, opens-new-tab).
  Elements are indexed `e1`, `e2`, ... for that perception only,
  with role/name/states/value (sensitive values redacted),
  viewport, scroll position, and a bounded untrusted text
  excerpt. `Perception::element_list_text` renders the compact
  indexed list a model planner consumes.
- **Grounding** (`ground`): element ref, role+name description,
  or raw point -> viewport coordinates (element centre clamped to
  the visible part). Invisible, geometry-less, off-screen,
  ambiguous, and missing targets refuse with recoverable codes
  (`ELEMENT_OFFSCREEN` tells the planner to scroll first).
  Normalized 0-1000 model coordinates convert both ways
  (`normalized_to_point` / `point_to_normalized`) and refuse
  out-of-range input instead of clamping into a different click.
- **Action space** (`BrowserAction`, fixed vocabulary):
  `navigate`, `click` (button/count/modifiers), `type`
  (targeted or focused, optional clear-first), `scroll`, `drag`
  (interpolated steps), `key` (chords, normalized names), `wait`,
  `screenshot`. Every action is validated and bounded before
  dispatch. There is deliberately no eval/arbitrary-JS, cookie,
  storage, download, or file-upload action.
- **Loop** (`run_browser_use`): observe -> plan (`Planner` seam;
  a model in the host, `ScriptedPlanner` offline) -> validate +
  ground -> safety gate -> human approval if required -> act ->
  re-observe -> verify the step's optional `Expectation`
  (URL/title/text/element/value/changed). `Done` can carry an
  expectation too: an unverified Done replans instead of
  claiming success.
- **Recovery / retry**: invalid or ungroundable actions and
  failed verifications return to the planner with the exact error
  (consecutive-failure cap). Driver failures retry **only** when
  provably not dispatched, after re-perceiving and re-grounding
  (exactly-once: dispatched/unknown outcomes stop the run as
  `OutcomeUnknown` and are never resent). Repeating the same
  action on an unchanged perception stops as `Stuck`; step and
  iteration caps stop as `StepLimit`.
- **Safety gates** (`evaluate_safety`, `BrowserUsePolicy`,
  `HumanApprover`): safety checks are the analogue of
  computer-use `pending_safety_checks` — while any check is
  present, explicit human approval is required in every mode,
  and denial stops the run with zero dispatch. Approval is
  required for payment/purchase, destructive, send/submit/
  publish, account/security, personal-data input, unknown-focus
  typing, raw-coordinate clicks, right-clicks, new-tab links or
  modified clicks, login-surface navigation, and cross-origin
  navigation. Human-only refusals (run stops as `NeedsHuman`,
  same tab handed to Ali): sign-in controls, CAPTCHA /
  human-verification surfaces, and typing into password / code /
  secret fields. Refused outright: `javascript:`/`data:`/`file:`/
  `chrome:` and credential-bearing URLs, plain http except
  loopback, blocked/non-allowlisted hosts, and browser-chrome
  shortcuts (close/new tab or window, address bar). Policy modes:
  `ConfirmRisky` (default), `ConfirmAll`, `ReadOnly`
  (scroll/wait/screenshot only).
- **One-browser rule**: `CdpBrowserDriver::attach_existing_tab`
  probes the already-running browser and attaches to an existing
  page tab (by target id, URL substring, or first page). It never
  launches a browser, never creates a tab, and never resets a
  profile; no browser/tab is an actionable error for the human,
  not a reason to open another one. The loop additionally refuses
  any driver whose identity reports a launched browser.
- **Monitor timeline**: every phase (observe, plan, ground,
  safety, approval, act, verify, recover, done) emits a
  `TimelineEvent` and a `WebsiteMonitorEvent` for the one unified
  bug monitor — codes, counts, sanitized URL, element ref only.
  Typed text, page text, and screenshot bytes never enter the
  timeline or monitor.

## Drivers

- `CdpBrowserDriver` — real tab over native CDP:
  `Runtime.evaluate` DOM snapshot + `Accessibility.getFullAXTree`
  fusion + `Page.captureScreenshot` for perception;
  `Input.dispatchMouseEvent` / `Input.insertText` /
  `Input.dispatchKeyEvent` / `Page.navigate` for actions, with
  honest dispatch certainty (a failure after mouse-press is
  unknown, never "not dispatched").
- `FixtureDriver` — local-page fixture executed offline,
  including a small HTML parser (`fixture_page_from_html`) for
  interactive elements, hidden/disabled state, and
  `data-reveals`/`data-hides`/`data-navigates` effects. It runs
  the identical loop/grounding/safety/verification code, with
  failure injection for retry proof. Its screenshot is a
  deterministic synthetic frame, labelled fixture evidence.

## Proof

```sh
cargo test -j2 -p unified-website browser_use
cargo run -j2 -p unified-website --example browser_use_fixture_check
```

- 22 targeted tests: grounding (centre/clamp/off-screen/
  ambiguity), normalized coordinates, perception redaction and
  bounds, action validation, navigate scheme/host rules, safety
  gates (payment/delete/submit/cross-origin approval; login/
  CAPTCHA/sensitive-input human-only refusal; read-only mode;
  browser shortcuts), fixture HTML parsing, full loop completion
  with verify + timeline + monitor (typed text absent), denied
  approval dispatching nothing, approved payment dispatching
  once, not-dispatched retry vs unknown-outcome no-resend,
  recovery from bad ref and failed verification, stuck and
  step-limit stops, unverified-Done replanning, drag/key/
  navigate, DOM-parse + accessibility fusion, existing-tab
  selection, CDP input parameter shapes, action JSON round-trip.
- Fixture/local-page harness: completes a 7-step goal on the
  local HTML fixture (type, click, verified result, scroll,
  drag, key, wait, screenshot, verified Done; 40 timeline/monitor
  events) and proves the payment safety gate (denied, 0 actions
  dispatched). No browser launched, no network.

## Proven / unproven

- **Proven (fixture)**: perception model, grounding, action
  validation, safety/approval gates, loop, recovery/retry,
  verification, stuck/step caps, timeline/monitor shape, DOM
  snapshot parsing and accessibility fusion, CDP input parameter
  construction, existing-tab selection.
- **Unproven (live)**: `CdpBrowserDriver` against a real tab.
  The one-browser rule forbids launching a second browser for
  proof, and no already-open browser was attached in this lane,
  so real-tab perception/action/screenshot proof remains pending
  on Ali's open browser (open a page there, attach by URL, run a
  low-risk goal, compare the timeline with what the tab did).
  Model-planner quality is likewise a host concern: the
  `Planner` seam is proven with a scripted planner, not with a
  live model.

## CLI / MCP surface (wave 17 wiring)

- CLI: `unified browser-use probe [--port=N] [--json]` — read-only.
  Without `--port` no CDP probe is attempted; with it, only the
  already-open browser on loopback is probed and only the browser
  identity + page-tab count are returned (no titles, URLs, cookies
  or storage). It never launches a browser or creates a tab.
- MCP: `browser_use_probe` (optional `debug_port`), listed in every
  profile, strict arguments.
- This surface reports status only; running a goal still goes
  through `run_browser_use` with a planner and human approver.
