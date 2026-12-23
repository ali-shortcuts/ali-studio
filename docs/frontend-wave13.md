# Frontend polish — wave 13 (lane G)

English-only, LTR, zero CDN/external requests, v0.1, local only.
Owned surfaces changed: `webchat/**`, this file,
`evidence/frontend-wave13/**`. No `crates/` edits, no cargo builds.

## What was fixed (all found by auditing wave 12, not restyling)

### Dead / dishonest controls
- **History delete was hover-only** — unreachable on touch
  (`visibility:hidden` until `:hover`). Now always visible under
  `@media (hover:none)`; keyboard path (Tab from title, reveal on
  `:focus-within`) verified.
- **Copy button lied**: it showed "Copied" even when the clipboard
  API was absent/rejected. Now awaits the promise, shows
  "Copy failed" + an error toast on failure.
- **No-match search states were dead ends** (Studio/News/Skills):
  they now offer a working **Clear search** that resets query +
  category (+ kind on Skills) and refocuses the search box.
- **Error Retry retried whichever conversation was open**, not the
  failed one. It now targets `state.lastFailed` and switches to it.
- **Toasts had no dismiss** and errors auto-vanished in 4.2 s:
  dismiss button added, errors get `role="alert"` and 8 s.

### Keyboard / focus
- Re-renders destroyed the focused control (Refresh, Try again,
  filter chips, history delete) and dropped focus to `<body>`.
  Focus is now restored to the successor control once the panel
  settles (`refocusWhenReady` / `refocusChip` / next history title).
- Model menu: Escape left focus inside the hidden menu; now returns
  to the model button. Added Home/End and `aria-activedescendant`.
- Skip link polluted the hash route (`#/chat` → `#panel-title`);
  it now focuses the section heading without touching the hash.
- Settings → Shortcuts dialog chain restored focus into the hidden
  Settings dialog; the original opener is preserved.
- Theme toggle now exposes `aria-pressed` + a state-specific label;
  Settings theme button text names the target theme.
- Narrow sidebar/activity overlays: outside click closes them, and
  `aria-expanded` stays in sync on every close path (`closeOverlays`).

### Loading / empty / error states + perceived performance
- **15 s rendered-page cache** (`logic.js isFresh`, unit-tested):
  revisiting Console/Studio/Telegram/News/Scanner/Skills inside the
  window reuses the rendered DOM — scroll, search text and focus
  survive, zero refetch (proven by request counting). Refresh,
  Settings save, token submit, retry and news-fetch force a reload.
  Errors are never cached. Pipeline is deliberately not cached
  (live view; its poll must restart on return).
- Panels expose `aria-busy` while loading; Refresh/Try again/model
  Refresh disable with a "Refreshing…/Loading…" label (no double
  submits). List screens use card-shaped skeletons, not stat blocks.
- Pipeline 4 s poll no longer clobbers a focused control, a playing
  video, or a hidden tab — it skips that tick and retries.
- Scripts load with `defer`; composer/model placeholders exist in
  HTML before JS runs.
- CSS: duplicated/dead rules in the 640 px block removed (rail tabs,
  model button, conn/agent-toggle overrides), page-head actions
  centre-aligned, empty output lines collapse, long stat values and
  badges wrap/ellipsize, sticky hover transforms disabled on touch.

## Asset sizes (measured before/after, this lane)

| File | Before raw | After raw | Before gzip -9 | After gzip -9 |
|---|---:|---:|---:|---:|
| index.html | 13,239 | 13,379 | 3,820 | 3,850 |
| style.css | 38,321 | 39,066 | 9,014 | 9,189 |
| logic.js | 38,948 | 39,355 | 12,253 | 12,445 |
| app.js | 97,501 | 104,848 | 23,978 | 25,664 |
| **Total** | **188,009** | **196,648** | **49,065** | **51,148** |

+8,639 raw (+4.6%) / +2,083 gzip (+4.2%) buys the fixes above; the
15 s page cache removes whole refetch+rerender cycles on revisit,
which dwarfs the one-time asset cost. Source stays unminified for
maintainability. **Backend gap (unchanged from wave 12, outside this
lane):** assets are still served uncompressed with no ETag, so every
load transfers the full ~197 KB instead of ~51 KB gzip / a 304.
Fix belongs in the serving code (`webchat_reply`), not `webchat/`.

## Evidence (`evidence/frontend-wave13/`)

Real headless Chromium (cached Playwright build) against the real
assets + `mock_gateway.py` (sample data in real `/api/v1` shapes,
labelled mock): **22 screenshots** — 8 sections, streamed chat +
activity, scanner result, light chat/news, settings, mobile
chat/pipeline/news/scanner, 320 px chat, plus 4 `unwired-*.png`
(assumed routes 404 → honest states; only expected 404 console
errors there, no page errors in data mode).

Checks run, all PASS:
- `node test_logic_wave13.js` — registry, envelope, shapes, 22
  contrast pairs ≥4.5:1, debounce, `isFresh`, English-only, zero
  external assets.
- `node audit_a11y.js` — 1440/390/320 px × 8 sections: accessible
  names, labelled inputs, targets ≥24 px, no horizontal overflow,
  chrome on-screen, visible focus (2 px solid) after first Tab.
  Visible controls per section: 12–27.
- `node audit_interactions.js` — 15 checks: skip-link hash, theme
  aria, model-menu keyboard + Escape focus, cache skip vs Refresh
  force (request-counted), focus restore after re-render/chip/
  delete, Clear search, toast dismiss, **zero external requests**,
  no page errors.
- `node --check` on `app.js`/`logic.js`.

## Unproven / API gaps (documented, not edited — backend is another lane)

- Wave-13 assets served by a rebuilt binary (no cargo in this lane);
  screenshots serve the real asset files via the mock.
- Still honestly assumed routes (404 → "Not wired in this build
  yet"): media tool catalog + run, news fetch, scan run, pipeline
  plan, skills catalog. No dead buttons: each reports its state.
- Asset gzip/brotli + ETag in the server (see sizes above).
- Real Windows browser rendering; populated real stores.
