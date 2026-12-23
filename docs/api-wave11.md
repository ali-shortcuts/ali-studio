# Screen APIs (wave 11, v0.1)

Standard JSON APIs feeding every frontend screen. All routes are
read-only `GET` under `/api/v1/*`, served by `unified serve` /
`unified console` on the loopback listener. English-only strings
(external content such as news headlines is data and may be in any
language).

## Auth and gates (identical to `/admin/*`)

- The listener binds `127.0.0.1` only; there is no non-loopback bind.
- Every route requires a loopback `Host` header (`localhost`,
  `*.localhost`, `127.0.0.0/8`, `::1`, optional port). Missing or
  non-loopback `Host` → `403 HOST_NOT_LOOPBACK` (DNS-rebinding guard).
- Cross-site `Origin` or `Sec-Fetch-Site: cross-site` → `403
  ORIGIN_NOT_LOOPBACK`. Absent `Origin` (curl, local tools) is allowed.
- Every `/api/v1/*` route requires the per-install admin token:
  header `X-Unified-Token: <token>` or `Authorization: Bearer <token>`
  (get it with `unified admin-token show`; the console keeps it in
  `sessionStorage` only). Missing/wrong token → `401
  ADMIN_TOKEN_REQUIRED` (the two cases are indistinguishable).
  Unusable token file → `503 ADMIN_TOKEN_UNAVAILABLE` (fail closed).
- No secret value is ever returned: provider API keys appear only as
  the environment-variable *name* plus a set/not-set boolean, the
  Telegram token only as configured/format-valid booleans, and URL
  userinfo/query/fragment are stripped from every URL in a response.
  Rejected token/Host/Origin values are never recorded in the monitor.

## Envelope

Success:

```json
{"ok": true, "data": { }, "meta": {"version": "v0.1", "generated_at_ms": 0}}
```

List endpoints add pagination to `meta` and put rows in `data.items`:

```json
{"ok": true,
 "data": {"items": [ ], "...": "endpoint-specific counts"},
 "meta": {"version": "v0.1", "generated_at_ms": 0,
          "pagination": {"limit": 50, "offset": 0, "total": 0,
                         "has_more": false, "next_offset": null}}}
```

Error (with the matching HTTP status):

```json
{"ok": false,
 "error": {"code": "INVALID_PAGINATION", "message": "limit must be 1..=200 and offset 0..=100000"},
 "meta": {"version": "v0.1", "generated_at_ms": 0}}
```

Pagination: `?limit=` 1..=200 (default 50), `?offset=` 0..=100000
(default 0). Invalid values are `400 INVALID_PAGINATION`, never
silently clamped. Non-GET methods are `405 METHOD_NOT_ALLOWED` with
`Allow: GET`. Unknown API paths are `404 NO_API_ROUTE`. Responses are
bounded: page caps, truncated previews, and hard file-size caps on
every state file read. No handler fsyncs per request (monitor writes
keep the core group-commit behaviour), and the news store is cached
by path/length/mtime so repeat reads do not reparse it.

Every request records a monitor start+finish/error pair under an
allowlisted operation name (`api_dashboard`, `api_news_search`, …) in
its section (gateway / telegram / news / scanner / media /
orchestration), and HTTP counters bucket by route template — a
caller-chosen path segment never becomes a monitor operation, a
metrics label, or stored state. Query text (for example a news
search term) is never recorded.

## Endpoints

All `GET`, all admin-token gated as above.

| Path | Screen | Response `data` |
| --- | --- | --- |
| `/api/v1` | index | `tool`, `version`, `auth`, `envelope` shapes, `endpoints[]` (`method`, `path`, `screen`) |
| `/api/v1/dashboard` | dashboard | light status (below) + `usage` (live totals) + `cards`: `telegram` counts, `news` (`available`, `articles`, `feeds_configured`), `scanner` (`checks`, `last_report_available`), `studio` (`projects`, `templates`, `queue` counts), `orchestration` (`available`, `task_counts`), `monitor` links. No monitor-file scan. |
| `/api/v1/status` | dashboard | `tool`, `version`, `uptime_ms`, `bind`, `port`, `sections` summary per section (gateway providers/models, website sites/mapped, media tools, news feeds, scanner checks, telegram token state). |
| `/api/v1/models?limit&offset` | models | `items[]` = gateway model rows (same rows as `GET /v1/models` `data`), `providers_total`, `providers_enabled`. |
| `/api/v1/providers?limit&offset` | models | `items[]`: `id`, `kind`, `base_url` (scrubbed), `enabled`, `priority`, `models`, `model_count`, `api_key_env` (name only), `api_key_env_set`, `breaker`, `health`, `usage` (live gateway snapshot); `enabled` count. |
| `/api/v1/usage` | usage | `scope`, `live` (this-process chat/token totals, per-provider and per-model), `gateway_usage[]`, `providers` counts, `ledger_endpoint` (`/admin/ledger` for file aggregates — this endpoint never scans files). |
| `/api/v1/monitor/timeline?limit&offset&section=` | monitor | `items[]` = monitor events, newest first, redacted; `order`, `section_filter`, `malformed_lines`. Window `offset+limit` must be ≤ 1000 (`400 WINDOW_TOO_LARGE`); filter by `section` for older events. `section` must be a plain token. |
| `/api/v1/monitor/issues?limit&offset&status=` | monitor | `items[]` = grouped issues (fingerprint, cause, section, count, first/last seen, status, regressed); `counts` (`open`/`resolved`/`ignored`/`snoozed`/`regressed`), `total_events`, `error_events`, `malformed_lines`, `truncated`. `status` ∈ `open,resolved,ignored,snoozed`. Triage stays `POST /admin/monitor/issues/status`. |
| `/api/v1/telegram/status` | telegram | token state (never the value), `registered_chats`, `report_cases`, `open_report_cases`, `pending_scam_flags`, bounded `chats[]`/`cases[]` previews (≤50), `official_route_guidance`, `real_telegram_proven: false` until the owner's live Bot API proof. |
| `/api/v1/telegram/review-queue?limit&offset` | telegram | `items[]` = scam-flag review items (`chat_id`, `message_id`, `sender_id`, `score`, `rules`, `state` — ids/rules/score only, no message text); `counts` (pending flags, review items, chats, cases, open cases). Nothing auto-reports; a human confirms or dismisses. |
| `/api/v1/news/headlines?limit&offset&category=&language=` | news | `items[]` = public articles, newest first, contract article shape **without** full text, summary truncated to 280 chars; `available`, `store_articles`, `feeds_configured`. `language` ∈ `fa,ps,en`. |
| `/api/v1/news/search?q=&limit&offset&category=&language=` | news | Same shape as headlines; `q` required, min length 2, max 200 chars, token-AND match over title/summary/source. Missing/short `q` → `400 INVALID_QUERY`. |
| `/api/v1/scanner/checks?limit&offset&category=&severity=` | scanner | `items[]`: `id`, `category`, `default_severity`, `base_confidence`, `title`, `remediation`, `mr_scanner_plugin`; `catalog_total`. `category` ∈ `headers,tls,dns,ports,cookies,watch`; `severity` ∈ `info,low,medium,high`. |
| `/api/v1/scanner/last-report` | scanner | `available`, `report` (saved report JSON, nested `findings`/`ports`/`resolved` arrays capped at 100 with `truncated: true`), or `available: false, report: null` when none saved. Corrupt/oversized → `503 SCANNER_REPORT_UNAVAILABLE`. |
| `/api/v1/studio/projects?limit&offset` | studio | `items[]`: `id` (file stem), `name`, `language`, `scenes`, `audio_tracks`, `subtitle_tracks`, `duration_secs`, `valid`, `validation_problems`; `available`, `invalid_project_files`. Narration text is not included. |
| `/api/v1/studio/templates?limit&offset&q=&category=` | studio | `items[]` = media gallery templates (`id`, `name`, `description`, `category`, `tags`, `default_preset_id`, `palette`, `intro_title`, `outro_title`, `scene_hints`, `preview`); plus `presets[]` and `categories[]`. `q` searches id/name/description/tags. |
| `/api/v1/studio/queue?limit&offset` | studio | `items[]`: `id`, `project_name`, `preset_id`, `output_file` (basename only), `priority`, `template_id`, `status` (`queued`/`running`/`done`/`failed`/`cancelled`), `progress_percent`, `stage`, `error` preview; `available`, `counts`. Corrupt/oversized → `503 STUDIO_QUEUE_UNAVAILABLE`. |
| `/api/v1/orchestration/runs?limit&offset` | orchestration | `available`, `run` (`id`, `saved_at_ms`, `generation`, `integrity_ok`, `task_counts`), `items[]` = checkpoint tasks (`id`, `title`, `depends_on`, `status`, `result_preview`, `cause_code`). Corrupt/oversized → `503 ORCHESTRATION_CHECKPOINT_UNAVAILABLE`. |

## State files read (honest empty states)

Sections without persisted state yet answer `available: false` with
empty items instead of invented rows. When the owning section saves
state, it lands at these conventional paths under the data dir and
the API picks it up with no code change:

| Section | File | Shape |
| --- | --- | --- |
| news | `<data_dir>/news.jsonl` | news crate `NewsDb` JSONL store (32 MiB read cap; corrupt → `503 NEWS_STORE_UNAVAILABLE`) |
| scanner | `<data_dir>/scanner/last-report.json` | scanner findings/report JSON (1 MiB cap) |
| studio projects | `<data_dir>/studio/projects/*.json` | media crate `StudioProject` JSON, ≤500 files, 1 MiB each; invalid files counted, not fatal |
| studio queue | `<data_dir>/studio/queue.json` | media crate `BatchQueue` (`{jobs}`) or `StudioQueue` (`{queue:{jobs},state}`) JSON (1 MiB cap) |
| orchestration | `<data_dir>/orchestration/checkpoint.json` | orchestration crate `Checkpoint` JSON (4 MiB cap), integrity verified on read |
| telegram | `<data_dir>/telegram.json` | existing wave-10 store (chats, report cases, review items) |

## Frontend notes

- Send the token header on every fetch; on `401` ask for the token
  again (same flow as the console). Keep it in `sessionStorage` only.
- Render with `textContent`, never `innerHTML`, for any string from
  these APIs (headlines, chat titles, project names are data).
- Poll `dashboard` for cards; use the per-screen endpoints for lists.
  `meta.pagination.next_offset` drives infinite scroll; stop when
  `has_more` is false.
- An `available: false` card is an empty state to render ("no report
  saved yet"), not an error. A `503` is a corrupt-state error to show
  with the envelope `message`.

## Live proof

`tests-live/wave11-api/run.sh` builds the binary, serves it on
loopback with a seeded data dir (news store, scanner report, studio
project/queue, orchestration checkpoint, telegram store), curls every
endpoint plus the auth/Host/Origin/pagination/method error cases, and
writes the transcript to `tests-live/wave11-api/transcript.txt`
(token value redacted). It exits non-zero on any failed check.
