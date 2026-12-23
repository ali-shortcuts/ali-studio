# Frontend — wave 11 (design system + app shell + Pipeline + Skills)

English-only, LTR, fully self-contained (no CDN, no external fonts/assets).
Still exactly the four embedded assets — `webchat/index.html`, `style.css`,
`logic.js`, `app.js` — so the existing `include_str!` wiring in
`crates/unified/src/wave10.rs` serves the new UI with **zero backend change**.
Served at `/chat/`; sections are hash routes (`#/chat`, `#/console`, …).

## Design system

Tokens in `style.css` `:root` (+ `html[data-theme="light"]` overrides):
color (bg/surface/border/text/muted, accent violet→teal gradient, ok/warn/
danger/info), type scale (`--fs-xs…--fs-2xl`, system font stack, mono),
spacing (`--sp-1…--sp-7`), radius (`--r-sm…--r-xl`, pill), shadows,
focus ring, easing. Components: rail tabs, app bar, buttons
(primary gradient / ghost / icon), switch, model picker, message bubbles
with avatars, activity timeline, stat cards, cards, tables, badges
(ok/warn/bad/info/accent), filter chips, progress bars, pipeline nodes +
animated connectors, skeleton shimmer, empty/error/token state cards,
dialogs, toasts, drop overlay. Micro-interactions: hover lift, panel
fade-rise, pop menus, typing dots, streaming caret, pulse live dot —
all disabled under `prefers-reduced-motion`.

Accessibility: skip link, `tablist` with roving tabindex + arrow/Home/End
keys, `aria-selected/controls`, labelled controls, `aria-live` messages /
activity / toasts, progressbar roles, focus-visible rings, dialog focus
trap + focus restore, Esc closes. Shortcuts: `Alt+1…8` sections,
`Ctrl+Shift+N` new chat, `Ctrl+/` shortcut list, `/` focus composer,
Enter send / Shift+Enter newline, model-picker arrow keys + Enter.
Responsive: desktop rail + sidebar + activity panel; ≤1180px activity
becomes a drawer; ≤900px history becomes a drawer; ≤640px bottom tab bar
(all 8 sections), compact app bar (agent/theme move into Settings).

## Screens

| Screen | What it shows | Data |
|---|---|---|
| Chat | history, model picker (gateway/website groups, search, manual, keyboard nav), streaming + reasoning + usage + copy, agent mode with live tool-activity timeline, attachments (button/drop/paste), suggestion chips, scroll-to-latest | real: `GET /v1/models`, `POST /v1/chat/completions` (SSE) |
| Console | stat cards (gateway, uptime, requests, models, bugs), sections table, doctor checks, usage, monitor issues, providers/models, ledger by model | real: `/admin/status`, `/admin/health`, `/admin/doctor`, `/admin/usage`, `/admin/models`, `/admin/monitor/issues`, `/admin/ledger?group=model` |
| Video Studio | searchable/filterable media-tool catalog, run form (JSON args), recent jobs | assumed (below) |
| Telegram | bot-token state, chats, anti-scam review queue, Reporting Center cases, official-route guidance, `real_telegram_proven` shown honestly | real: `GET /admin/telegram` |
| News | story cards (source/province/language), province filter + search, fetch-a-feed form | assumed |
| Scanner | scan form (host + ports, validated), result card (open ports, banners, security headers, confidence), history | assumed |
| Pipeline | describe-a-video form, run list, **live plan/skills pipeline** (nodes with step, skill badge, status, per-step + overall progress, outputs), auto-poll every 4s while running, final video preview + download | assumed |
| Skills | catalog stats, search, category chips, native vs engine-driven filter + badges, tools list, "Use in Pipeline" | assumed |

No dead UI: every control either calls a real/assumed endpoint and shows
the result, or the screen renders an honest state — skeleton while
loading, empty state, error with retry, **401 → admin-token paste form**
(token kept in `sessionStorage`, sent as `X-Unified-Token`, also editable
in Settings), **404 on an assumed route → "Not wired in this build yet"**
naming the missing route. Nothing is faked.

## Assumed endpoints (backend does not expose these yet)

Registry lives in `logic.js` `ENDPOINTS` (`assumed: true`); payload
readers are tolerant (several key spellings accepted — see
`normalizeNews/MediaTools/Scan/Skills/PipelineRun`). Shapes the UI sends:

| Method & path | Request | Expected response (any of the listed keys) |
|---|---|---|
| `GET /admin/media/tools` | — | `{tools:[{name, category, description}]}` |
| `POST /admin/media/run` | `{tool, args:{…}}` | any JSON result / error |
| `GET /admin/media/jobs` | — | `{jobs:[{id, tool, status, created_at}]}` |
| `GET /admin/news?limit=50` | — | `{items:[{title, link, source, summary, published, province, language}]}` |
| `POST /admin/news/fetch` | `{url}` | `{ok, items}` |
| `POST /admin/scan` | `{host, ports?:[int]}` | `{host, ip, confidence, ports:[{port,state,service,banner}], headers:[{name,status,value}]}` |
| `GET /admin/scan/history` | — | `{scans:[{host, ports, created_at}]}` |
| `GET /admin/pipeline/runs` | — | `{runs:[run]}` |
| `GET /admin/pipeline/runs/{id}` | — | `run` (or `{run}`) |
| `POST /admin/pipeline/plan` | `{prompt}` | `run` (or `{run}`) |
| `GET /admin/skills` | — | `{skills:[{id, name, description, category, kind:"native"\|"engine", version, tools:[…]}]}` |
| `GET /admin/skills/{id}` | — | reserved in registry; not called yet |

`run = {id, title, status, created_at, progress?, video_url?, download_url?,
steps:[{id, title, skill, detail, status:pending|running|done|failed,
progress?, output?}]}`. `video_url`/`download_url` are same-origin paths
(e.g. `/admin/media/file/<name>`); the preview uses a native `<video>`
element. All assumed routes are expected behind the same admin-token +
loopback gate as the other `/admin/*` routes. Live updates use 4-second
polling of `GET /admin/pipeline/runs/{id}` (no SSE assumed).

## Wired vs awaiting backend

- **Wired to real routes now:** Chat, Console, Telegram (plus Settings
  admin-token handling for all admin screens).
- **Awaiting backend (honest unavailable state until then):** Video
  Studio, News, Scanner, Pipeline, Skills — screens, forms, validation,
  search/filter and rendering are complete against the shapes above.

## Evidence

`evidence/wave11-frontend/` — real headless-Chromium screenshots of the
real assets against `mock_gateway.py` (sample data, labelled as mock):
all 8 screens, streamed chat + activity, scanner result, light theme,
settings, mobile chat/pipeline, plus `unwired-*.png` (assumed routes
404 → honest state). `test_logic_wave11.js` covers the new pure helpers;
the wave-10 logic suite still passes unchanged (chat contracts intact).

## Unproven

- Real binary serving the new assets (needs a rebuild; assets are
  embedded, so no code change — but not re-proven here).
- Console/Telegram against the real admin API with a real token
  (mock shapes mirror `crates/unified/src/main.rs` / `wave10.rs`).
- Every assumed route above; pipeline video preview/download.
- Real Windows browser rendering.
