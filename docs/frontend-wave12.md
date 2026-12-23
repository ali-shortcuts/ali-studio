# Frontend/backend polish — wave 12 (lane 4)

English-only, LTR, zero CDN, v0.1, local only. Owned surfaces changed:
`webchat/**`, `crates/unified/src/wave11_api.rs`, this file,
`evidence/frontend-wave12/**`. Nothing else was touched.

## Headline: read screens now use the real `/api/v1/*` APIs

Wave 11 built 18 standard screen APIs but the frontend still called
assumed `/admin/*` read routes that 404. Wave 12 wires the reads:

| Screen | Before (assumed, 404) | Now (real) |
|---|---|---|
| News list | `GET /admin/news` | `GET /api/v1/news/headlines?limit=50` (article objects: source/province/category) |
| Scanner history | `GET /admin/scan/history` | `GET /api/v1/scanner/last-report` + `GET /api/v1/scanner/checks?limit=1` (catalog size) |
| Studio jobs | `GET /admin/media/jobs` | `GET /api/v1/studio/queue?limit=50` — shown even while the tool catalog is unwired |
| Pipeline runs | `GET /admin/pipeline/runs` | `GET /api/v1/orchestration/runs?limit=200` (saved checkpoint; `blocked` steps, dependencies, cause codes; 4 s poll refreshes the checkpoint, not the assumed per-run route) |

Envelope `{ok,data,meta}` is unwrapped in one place (`logic.js`
`unwrapApi`, applied by `apiFetch` for `apiV1` endpoints). Still honestly
assumed (404 → "Not wired in this build yet", never faked): media tool
catalog + run, news fetch, scan run, pipeline plan, skills catalog.
No dead buttons: every visible control either calls a real route, calls
an assumed route and reports its honest state, or is a local UI action.
The a11y audit inventories 12–27 visible controls per section/viewport,
all with accessible names (see Evidence).

## Performance numbers (measured, local)

### Asset sizes (the 4 embedded files)

| File | Wave 11 raw | Wave 12 raw | gzip -9 | brotli 11 |
|---|---:|---:|---:|---:|
| index.html | 12,545 | 13,239 | 3,820 | 3,088 |
| style.css | 35,730 | 38,321 | 9,014 | 7,973 |
| logic.js | 34,217 | 38,948 | 12,253 | 10,678 |
| app.js | 94,644 | 97,501 | 23,978 | 20,486 |
| **Total** | **177,136** | **188,009** | **47,944** | **42,225** |

+10,873 raw bytes (+6.1%) buys the `/api/v1` wiring, contrast/touch/
responsive fixes. The binary still serves assets uncompressed with
`Cache-Control: no-cache` and no ETag (serving code is `wave10.rs`,
outside this lane): every page load re-downloads the full 188 KB.
**Coordinator follow-up:** gzip/brotli + ETag in `webchat_reply` would
cut transfer to ~48 KB / ~42 KB and make revalidation a 304.

Frontend runtime: search inputs debounced (120 ms; model search 80 ms),
messages scroll handler rAF-throttled + passive, `content-visibility:
auto` on item cards, `transition: all` removed, backdrop blur disabled
on small/coarse-pointer screens.

### API latency (real binary, isolated temp config, sequential warm, n=15)

Binary measured is the pre-wave-12 build (`target/release/unified`,
2026-12-22 06:30 UTC) — it contains wave-11 APIs and wave-11 assets.
Full JSON: `evidence/frontend-wave12/perf-baseline-pre-wave12.json`;
reproduce with `evidence/frontend-wave12/perf_probe.py`.

| Route | Bytes | p50 ms | p95 ms |
|---|---:|---:|---:|
| `/api/v1` | 1,646 | 0.82 | 2.43 |
| `/api/v1/dashboard` | 1,626 | **100.71** | 187.53 |
| `/api/v1/status` | 769 | **107.15** | 204.78 |
| `/api/v1/models` | 296 | 2.62 | 12.00 |
| `/api/v1/providers` | 917 | 3.23 | 7.23 |
| `/api/v1/usage` | 636 | 2.38 | 4.36 |
| `/api/v1/monitor/timeline` | 11,387 | 9.52 | 66.59 |
| `/api/v1/monitor/issues` | 317 | 1.35 | 4.81 |
| `/api/v1/telegram/status` | 1,178 | 0.73 | 1.32 |
| `/api/v1/telegram/review-queue` | 397 | 2.88 | 7.09 |
| `/api/v1/news/headlines` | 390 | 1.73 | 7.23 |
| `/api/v1/news/search?q=test` | 392 | 1.10 | 2.65 |
| `/api/v1/scanner/checks` | 12,841 | 1.45 | 3.80 |
| `/api/v1/scanner/last-report` | 204 | 2.00 | 6.18 |
| `/api/v1/studio/projects` | 352 | 2.32 | 10.73 |
| `/api/v1/studio/templates` | 7,237 | 3.68 | 57.02 |
| `/api/v1/studio/queue` | 343 | 6.76 | 54.58 |
| `/api/v1/orchestration/runs` | 336 | 1.58 | 5.50 |
| `/chat/` + assets | 177,136 total | 2.5–5.0 each | ≤9.53 |

Shared box under parallel lanes: treat p95 as contention, p50 as signal.
All 18 APIs answered 200 with `Cache-Control: no-store`.

### Backend fix: the ~100–300 ms status/dashboard outlier

Root cause: `light_status` rebuilt static catalog counts per request —
`unified_media::media_tool_names()` / `media_dispatchable_count()`
(media catalog construction, ~100 ms by CLI timing), website sites,
scanner checks. Fix in `wave11_api.rs`: `static_counts()` computes them
once per process (`OnceLock`); per-request work is now config/env reads
only, like the 1–3 ms sibling routes. **Expected after rebuild:
status/dashboard p50 in the same few-ms band as models/providers —
not yet measured, because no full rebuild was run in this lane**
(and `cargo check -p unified` was blocked by another lane's mid-edit
`crates/website` compile error; see Unproven).

More backend polish in the same file:

- Orchestration checkpoint cached by (path, length, mtime), like the
  news store: dashboard/pipeline polls no longer reparse + reverify.
- Page-only work: monitor timeline redacts only the returned page
  (was: every event in the file) with a 64 KiB read buffer; monitor
  issues / scanner checks / studio templates / studio queue /
  telegram review-queue serialize or clone only the requested page.
- `scrub_value` and news search no longer lowercase-copy every string
  (allocation-free ASCII case-insensitive search; semantics preserved,
  unit-tested).
- Every `/api/v1/*` response carries `Server-Timing: api;dur=<ms>`.
- New unit test: scrub/CI-search exactness + static-count stability.

## Accessibility

Measured contrast failures fixed (WCAG AA 4.5:1 for small text).
Before → after, worst cases: light-theme ok 1.62 → 5.37, warn 1.76 →
5.80, info 1.88 → 5.93, danger 2.75 → 5.67, accent-2 text 2.49 → 5.24,
faint 3.13 → 5.54 (light) / 3.91 → 5.91 (dark); white on gradient stops
2.49–4.86 → 5.30–7.10 (stops darkened; bright teal kept for dark-theme
text/icons); white on Stop button 2.75 → 5.67 (`--danger-solid`).
All 22 token pairs are asserted ≥4.5 in `test_logic_wave12.js`.
Borders strengthened (light input border 3.43:1).

Also: focus-visible now has a real 2 px outline (was box-shadow only);
history rows no longer nest a delete button inside a `role=button`
(title is a real button, `aria-current` on the active chat); tables are
keyboard-scrollable labelled regions; skeletons announce "Loading…"
(`role=status`) with the shimmer decorative; state-card icons are
`aria-hidden`; eye toggles expose `aria-pressed` + Show/Hide labels;
toggles get `aria-controls`; composer hint is `aria-describedby`
(was `aria-hidden`); temperature value is `aria-live`; document title
keeps `— v0.1`; `color-scheme` + `theme-color` metas; Settings gains a
Keyboard-shortcuts entry (the rail Keys button is hidden on phones, so
shortcuts were unreachable there); `prefers-contrast: more` and
`forced-colors` support added; reduced-motion already covered.

Touch targets: icon buttons 40 px, filter chips 38 px, small ghost/
copy/chip-remove/history-delete ≥32 px, news title links ≥24 px
(audit-caught 22 px). Coarse pointers: main controls ≥44 px, inputs
16 px (no iOS focus zoom).

## Responsive

- **320 px bug fixed:** the app bar was pushed off-screen (flex
  min-height) — `#shell`/`#chat-column` now `min-height: 0`, app bar
  `flex-shrink: 0`. Proven by screenshot `17-narrow320-chat.png` and an
  audit assertion that app bar/rail stay on-screen at 1440/390/320 px.
- Bottom tab bar scrolls horizontally with ≥58 px × 52 px tabs instead
  of squeezing 8 labels to 9.5 px.
- Card grids use `minmax(min(260px,100%),1fr)` (no 320 px overflow);
  toolbar/token inputs shrink; dialogs and shortcut list compact;
  model button capped at 38 vw; placeholder shortened to `Message…`
  (was wrapping/clipping in the composer).

## Evidence (`evidence/frontend-wave12/`)

Real headless Chromium (cached Playwright build) against the real
assets + `mock_gateway.py` (sample data in real `/api/v1` envelope
shapes, labelled mock): **22 screenshots** — 8 sections, streamed chat
+ activity, scanner result, light chat + light news, settings, mobile
chat/pipeline/news/scanner, 320 px chat, plus `unwired-*.png`
(assumed writes/catalog 404 → honest state; News/Pipeline still render
from real reads, which is the wiring proof). No page errors in data
mode; unwired mode logs only the expected assumed-route 404s.

Checks run:

- `node test_logic_wave12.js` — PASS (registry, envelope, news/
  pipeline/scan shapes, 22 contrast pairs, debounce, English-only,
  zero external assets).
- `node audit_a11y.js` — PASS at 1440/390/320 px × 8 sections:
  accessible names, labelled inputs, targets ≥24 px, no horizontal
  overflow, chrome on-screen, visible focus after first Tab
  (2 px solid outline at every width).
- `node --check` on `app.js`/`logic.js` — PASS.
- `perf_probe.py` against the real binary — table above.
- `cargo check -p unified` (CARGO_BUILD_JOBS=1, once) — **blocked**:
  another lane's in-progress `crates/website/src/lib.rs` does not
  compile (unknown prefix errors), so the check never reached
  `crates/unified`. The wave-12 Rust changes are therefore
  **not compiler-verified in this lane**; they are small, typed
  against existing signatures, and unit tests were added for the new
  helpers. Coordinator: rerun check + `cargo test -p unified
  wave11_api` after the website lane lands, then rebuild and rerun
  `perf_probe.py` to confirm status/dashboard latency and
  `Server-Timing`.

## Unproven

- Post-fix `/api/v1/status` + `/api/v1/dashboard` latency (needs rebuild).
- Wave-12 assets served by a rebuilt binary (screenshots use the mock
  serving the real asset files; shapes mirror `wave11_api.rs`).
- Real data in News/Scanner/Studio/Pipeline screens (empty stores
  answer `available:false` honestly; populated stores unproven here).
- Skills catalog + all write actions (no backend routes yet).
- Real Windows browser rendering.
