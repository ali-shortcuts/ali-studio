# webchat — Unified app shell (v0.1, wave 19)

Eight sections in one polished shell: **Chat, Console, Video Studio,
Telegram, News, Scanner, Pipeline, Skills** (hash routes `#/chat` …
`#/skills`). Full design-system / endpoint documentation:
`docs/frontend-wave18.md`. Evidence: `evidence/wave18-design/`
(before/after screenshots + design audit).

Static, fully self-contained web-chat UI for the unified native tool
(CLI/Linux side). English only, LTR only. No CDN, no external fonts, no
external requests of any kind: three files, nothing else.

| File | Purpose |
|---|---|
| `index.html` | App shell (rail tabs, app bar, 8 panels, settings + shortcuts dialogs) |
| `style.css` | Design system: color/type/spacing/radius/shadow tokens, dark + light, cards/tables/badges/pipeline nodes, skeleton/empty/error states, responsive rail→bottom bar |
| `logic.js` | Pure logic, no DOM/network: SSE parser, stream accumulator, model grouping, request building, safe markdown-lite, browser agent tools, section/endpoint registry, payload normalizers (news/media/scan/skills/pipeline), formatters |
| `app.js` | DOM wiring: shell routing, fetch streaming, agent loop, history, settings, attachments, Console/Studio/Telegram/News/Scanner/Pipeline/Skills screens |

## Serving contract (embedded in the binary, served at `/chat/`)

The UI assumes it is served **same-origin with the gateway**, under `/chat/`:

```
GET /chat            -> 302 to /chat/   (or serve index.html directly)
GET /chat/           -> index.html     text/html; charset=utf-8
GET /chat/index.html -> index.html     text/html; charset=utf-8
GET /chat/style.css  -> style.css      text/css; charset=utf-8
GET /chat/logic.js   -> logic.js       text/javascript; charset=utf-8
GET /chat/app.js     -> app.js         text/javascript; charset=utf-8
```

Assets reference each other with **relative** paths (`style.css`, `app.js`),
so the same files also work under any other mount prefix. API calls go to
`<baseUrl>/v1/models` and `<baseUrl>/v1/chat/completions`, where `baseUrl`
defaults to empty = same origin, and is user-editable in Settings (e.g.
`http://127.0.0.1:8787` when the page is opened from disk or another port;
that cross-origin case needs CORS on the gateway, same-origin does not).

Recommended binary wiring: embed the four files with `include_str!` so the
single binary serves `/chat/` with no runtime file dependency, **and** ship
the `webchat/` directory in the Linux tarball next to the binary so the
assets are inspectable/replaceable. Serving from the adjacent `webchat/`
directory (when present) with embedded fallback gives both. Suggested
headers: `Cache-Control: no-cache` (assets change per release) and a strict
CSP such as `default-src 'self'; img-src 'self' data:; style-src 'self';
script-src 'self'; connect-src 'self' http://127.0.0.1:* http://localhost:*`
(the page makes no other requests; `data:` is for attachment previews only
if added later — currently unused). Apply the same loopback Host/Origin
gate as `/console`.

## What it does

- **Model picker** from `GET /v1/models`: grouped into *Gateway models* and
  *Website models* (owner/id names a known website site: duckai, gemma,
  arena, deepseek, t3-chat, g4f, askai, infinall), clean display names
  (provider prefix stripped, raw id in tooltip and in the request),
  embedding-only rows excluded, search filter, manual model-name entry,
  refresh. It shows exactly what the gateway returns — if website models
  are not yet exposed via `/v1/models`, that group is simply absent.
- **Streaming chat** over SSE (`stream: true`, `stream_options.include_usage`):
  incremental token rendering, collapsible reasoning (`reasoning_content`),
  refusal text, token-usage footer, copy button, Stop button (AbortController),
  error banner with Retry, honest 401/network messages.
- **Live tool-activity panel**: chronological rows — waiting, streaming,
  tool call, tool result, done (with `finish_reason`), error, stopped.
- **Agent mode** toggle: sends `tools` (`get_current_time`, `calculate`)
  with `tool_choice: "auto"`; tool calls are executed **in the browser**
  (safe arithmetic parser, no `eval`) and results are sent back as `tool`
  messages, looping up to 8 rounds. Whether a given gateway/website model
  actually emits tool calls depends on that model/provider — the UI never
  fakes a tool call.
- **File attach** (button, drag-and-drop, paste; max 6 files, 5 MiB each):
  images go as OpenAI `image_url` data URIs (base64), text files inline as
  fenced text, other binaries as a labelled base64 text part. Nothing is
  silently dropped.
- **History** in `localStorage` (conversations, titles from first user
  message, delete, restore model per conversation; heavy attachment payloads
  are stripped if storage quota is hit).
- **Settings**: gateway base URL, virtual key (kept in `sessionStorage`
  only, sent as `Authorization: Bearer …`, never persisted to disk),
  system prompt, temperature. Theme dark/light persisted.
- **Safety**: model output is rendered through an escaping markdown-lite
  renderer (fenced/inline code, bold/italic, headings, lists, http(s)
  links only); raw HTML from a model never reaches the DOM.

## Data wiring (wave 16)

Every registered endpoint is a real backend route (verified against
`crates/unified` route tables); no control points at an assumed route.
Read screens use the standard screen APIs (`/api/v1/*`, envelope
`{ok,data,meta}`, pagination meta preserved for "showing X of Y"):
Studio projects/templates/queue, Telegram status + review queue, News
headlines, Scanner last report + check catalog, Pipeline orchestration
checkpoint. Admin routes cover Console, media tool catalogue + run
(schema-aware form: required arguments from `inputSchema`), news feed
fetch (fetched items shown inline; stored headlines unchanged), scan
run, pipeline plan + persisted runs list/detail (merged with the
checkpoint; native-router brain and not-yet-rendered state shown
honestly), and the full skills catalog (`limit=1000`, tested badges).
Wave 16 also wires the real routes no screen called before: Console
tabs (Overview / Live & breakers / System — `/admin/live`,
`/admin/circuit-breaker`, `/admin/monitor/tail`, `/admin/engines`,
`/admin/agent/summary`, `/admin/config`, `/admin/companion`, lazy-loaded
per tab), monitor-issue triage (`POST /admin/monitor/issues/status`),
the Studio natural-request planner (`POST /admin/studio/plan` and
`/plan/enqueue`), and skill detail (`GET /admin/skills/{id}`).

## Agent behavior card (wave 19)

The Live activity panel carries the Agent card, backed by the same
persisted behavior store as the CLI (`unified goal …`,
`unified behavior …`, `unified browser-use …`,
`unified computer-use …`) and the MCP behavior tools, via the
admin-token-gated `/admin/agent/*` routes: voice/text toggle (browser
SpeechRecognition; unavailable browsers fail closed to text, never a
fake transcript), Guide/Do segmented control (Guide annotates and
dispatches nothing), overlay annotation + watch/approval/budget/
takeover cards, Stop button and Esc-twice stop, cursor/action speed
sliders, custom instructions, rebindable in-page shortcut, sensitive
review and overlay/watch/Esc-twice toggles, usage budget meter with
explicit Continue past a pause, live timeline polling, goal
plan/run/status/resume (approve & resume)/cancel/schedule/takeover,
and browser-use / computer-use probe, plan and typed-actions calls.
Browser actions dispatch only into the one already-open tab (debug
port required in Do mode); live desktop execution fails closed on the
backend and the exact refusal is shown. Without the admin token the
card stays local-only and says so.

## Honest limits

- Assets are embedded at build time; a binary built before this
  round serves the older assets until rebuilt (no cargo in this lane).
- Real gateway tool-call passthrough per provider/model is unproven here.
- Website models appear only if `/v1/models` exposes them.
- Cross-origin base URL use needs gateway CORS (same-origin needs none).

## Wave 21 UI fixes

Agent-mode Send (toast no longer eats clicks; tool-rejection retries
without tools), doctor `{en,fa}` details, Sections object-map rows,
pipeline result rendering (elapsed progress, runs polling, pending
result survives Refresh), progressive Console cards, authenticated
Telegram dashboard button, bundled news sources fetch, browser-saved
scanner history merged with backend history, internal predecessor
names cleaned from all display text, single admin-token gate per
screen with locked actions, Settings dialog sticky head/actions,
Skills registry totals from payload counts (120-card render cap),
mobile bottom nav fits all 8 sections, suggestion chips send.
