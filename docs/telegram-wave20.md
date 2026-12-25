# Telegram depth — wave 20 (lane D)

Native Rust section of the unified tool (v0.1, local only, no GitHub).
This lane owns `crates/telegram/**` and this doc. Wave 20 deepens
**mock, webhook, media-send and the dashboard equivalent** together.
**Real Telegram is still unproven** — that needs Ali's bot and test
group through the secure token route; `real_telegram_proven` stays
`false` everywhere.

## Hard boundaries (unchanged, by construction)

Lawful Bot API only, in Ali's own groups/channels where his bot is
administrator. No spam, forced member adding, mass/fake reporting,
artificial views/reactions, private scraping (no user session /
MTProto), unban or limit bypass. A ban/restriction is Telegram's
decision and only ever a human-approved proposal. Token/secret come
only from the environment/secure config and are never logged,
journaled, monitored, rendered or put in chat. English UI; message
content is data.

## Dropped by design (not deletion blockers)

Per Ali's rule, incompatible/meaningless/harmful parts of the
original tools are dropped entirely and replaced by a compatible,
stronger equivalent; they are documented here and never block
deleting the originals:

- **User-session/MTProto scraping, member lists, phone/online data**
  → dropped; Bot-API analytics over observed events only.
- **Spam, forced member adding, artificial views/reactions** →
  dropped; consent-based invite links + join-request approval.
- **Mass/fake reporting, guaranteed-ban promises** → dropped;
  evidence Reporting Center for Telegram's official flow, human
  review, ban is Telegram's decision.
- **Token-bearing download URLs / webhook URL echo** → dropped;
  sanitized `FileInfo`/`WebhookInfo` (presence/counts only).
- **Auto-ban/auto-approve automation** → dropped; proposals wait
  for explicit human approval, destructive ones approve+execute in
  one explicit command or not at all.

## What was added

### Webhook (`bot_api.rs`, `ingest_cli.rs`)

- `SetWebhookOptions` + `set_webhook_with_options` with local
  validation (`validate_webhook_registration`): HTTPS only, plain
  host without credentials, explicit port must be 443/80/88/8443,
  secret 1-256 chars of `A-Za-z0-9_-`, `max_connections` 1..=100,
  `allowed_updates` a non-empty subset of the supported kinds
  (deduped). Refusals send nothing and never echo the URL path.
  Historical `set_webhook(url, secret)` delegates with defaults —
  now also refusing `http://` locally instead of failing at Telegram.
- `delete_webhook_with(drop_pending_updates)`; the default keeps
  pending updates, dropping is an explicit owner choice. CLI:
  `webhook set --max-connections=N --drop-pending`,
  `webhook delete --drop-pending`.
- `WebhookInfo` gains `has_custom_certificate`,
  `last_synchronization_error_date`, `ip_address_present`
  (presence only, never the address; `serde(default)` back-compat)
  and `health(now)` → `WebhookHealth`: polling-conflict flag,
  backlog level (none/small/backlog/severe), last-error age,
  English summary. CLI `webhook info` surfaces the health fields.

### Media send (`media.rs`)

- `send_media_group` (album): 2-10 items, Bot API mixing rules
  enforced locally (photo/video together, documents only with
  documents, audio only with audio, animation/voice ungroupable),
  per-item source/caption/spoiler validation, reply/disable-
  notification options, fail-closed on a message-count mismatch.
- `get_file` → sanitized `FileInfo` (id/unique-id/size/path
  presence). Telegram's `file_path` is never carried because the
  download URL built from it embeds the bot token.

### Dashboard equivalent (`dashboard.rs`)

- New optional inputs: `webhook`, `schedule`, `report_cases`.
  Snapshot gains `webhook` (health), `schedule` (rule/occurrence
  counts by status) and `reporting` (case counts by status, no
  evidence/target detail) sections; completeness flags and
  next-steps cover severe backlog, delivery error, pending
  schedule approvals and ready evidence cases. HTML renders the
  three sections plus ingestion warnings. Existing callers pass
  `None`/default and render exactly as before.

### Mock end-to-end (`mock_wave20.rs`, example, integration test)

`run_mock_wave20()` — validated webhook registration (6 local
refusals send nothing) → sanitized info/health (severe backlog) →
secret-checked receiver ingestion, exactly once across a retry →
3-item album + mixing guards + sanitized `getFile` → dashboard
with webhook/schedule/reporting sections → explicit-drop delete.
Leak scan over snapshot/HTML/info/file surfaces for the token
sentinel, webhook secret, URL path, caption marker, file path and
IP address.

```sh
CARGO_BUILD_JOBS=2 cargo run -j2 -p unified-telegram --example wave20_mock
```

## Coordinator wiring points

1. Binary dashboard route: pass `webhook` (from `get_webhook_info`),
   `schedule` and `report_cases` into `DashboardInputs` when wired;
   `None` renders the honest absent section.
2. Serve loop: surface `WebhookHealth` in status/readiness; keep
   exactly one of polling/webhook (health names the 409 conflict).
3. Media album/getFile are library surfaces for CLI/console/MCP
   send paths; same one-chat, local-guard model as single media.

## Tests

Baseline 108 passed. Wave 20 adds 1 unit + 2 integration tests.
Final: **111 passed, 0 failed** (102 lib + 3 wave-14 + 2 wave-15 +
2 wave-16 + 2 wave-20), isolated `CARGO_TARGET_DIR` due to parallel
lane CPU/build-lock contention; `wave20_mock` example `allOk:true`.

## Honest unproven

- **Real Telegram**: no live bot, group, polling, webhook delivery,
  album send or file download has been proven — mock-proven only.
- Album upload-by-multipart (`attach://`) is not implemented;
  albums use `file_id`/HTTPS URL items (single-media upload exists).
- Nothing pushed/published; local v0.1 only.
