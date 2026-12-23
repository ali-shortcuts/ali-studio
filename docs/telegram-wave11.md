# Telegram ingestion — wave 11 (lane 1)

Native Rust section of the unified tool (v0.1, local only). This lane
owns `crates/telegram/**`, `tests-live/wave11-telegram/` and this doc.
It does **not** edit `crates/unified`, `dist/` or `BUILD-REPORT-FA.md`;
the coordinator wires the public API below into the binary.

## What was built

`crates/telegram/src/ingestion.rs` — exactly-once Telegram update
ingestion over the existing wave-10 modules:

- **Long polling**: `Ingestor::poll_once` / `poll_loop` call
  `BotApi::get_updates` from the persisted offset, ingest the batch in
  `update_id` order, back off on retryable failures (transport, 429
  honouring `retry_after`, 5xx; exponential to a 60 s cap), and stop
  immediately on non-retryable failures (401 bad token, 409 webhook or
  another poller active) instead of hammering Telegram.
- **Webhook receiver logic**: `WebhookReceiver` verifies the
  `X-Telegram-Bot-Api-Secret-Token` header (constant time, via the
  existing `verify_webhook_secret`) *before* parsing, enforces a
  1 MiB body cap, then parses one update. `Ingestor::handle_webhook`
  dedups + routes it; `IngestError::webhook_http_status()` maps
  failures to 401/400/500 (never 200 on a store failure — Telegram
  must retry, and dedup makes the retry safe).
- **Exactly-once**: persisted `update_id` dedup set + pruned-horizon
  watermark (`IngestConfig::dedup_retention`, default 10,000).
  Commit ordering per update: dedup check → classify/score/decide on
  clones into one journal record (ids/counts/rule codes only) →
  journal append + fsync (**commit point**) → apply to live state via
  the same `apply_record` path used for crash-recovery replay →
  advance offset → monitor events. A crash before the commit loses
  only memory and Telegram redelivers; a crash after it replays from
  the journal and the redelivery is deduped. The offset is confirmed
  to Telegram only by the next `getUpdates`, i.e. after the commit.
  A torn journal tail (crash mid-append) is detected and truncated on
  load; corruption anywhere else fails closed with a clear error.
- **Routing**: every accepted update feeds `Analytics` (same counting
  as `Analytics::ingest`, proven by test), message-like updates are
  scored by `antispam` with real sender context built from ingested
  history (flood rate, new-member window, duplicate-text fingerprint —
  hash only, text never stored), evaluated by `AutomationEngine`, and
  anti-scam-flagged into the reporting `ReviewQueue`. Join requests
  queue as `PendingJoinRequest`. Edited messages re-score but never
  create a second review item for the same chat/message. Unknown
  future update kinds are deduped and the offset advances, so they
  can never stall ingestion. `my_chat_member` surfaces bot
  promotion/demotion as a monitor particle + `bot_status` outcome.
- **Human review only**: ingestion never bans, restricts, deletes,
  warns, reports, approves or declines anything. Automation
  `Warn`/`Delete` are decisions *returned* to the caller; destructive
  proposals wait in the queue and approval returns the action plus a
  bound `HumanConfirmation` for `BotApi::moderate`. A confirmed scam
  flag becomes a report **draft** only via the existing
  `reporting::draft_from_review`; submission is the human using
  Telegram's official flow, and **a ban is Telegram's decision** —
  never guaranteed. Human decisions (scam confirm/dismiss, automation
  approve/reject, join-request resolution, member-count snapshots)
  are journaled with the same commit ordering, so decided items never
  reappear as pending after a restart.
- **Compaction**: `Ingestor::compact(now)` snapshots aggregates,
  queues, dedup window and sender context (`snapshot.json`, atomic
  rename + fsync) and truncates the journal. Generation-stamped
  journal lines make the crash window between snapshot and truncate
  safe. Decided review items are kept for audit in v0.1, so
  compaction bounds the journal, not decided-history growth.
- **Monitor particles** (one unified `bugs.jsonl`, ids/counts/codes
  only — never token, secret or message text):
  `telegram_ingest_update`, `telegram_ingest_duplicate`,
  `telegram_ingest_invalid`, `telegram_ingest_store_failed`,
  `telegram_scam_flag_raised`, `telegram_join_request_queued`,
  `telegram_bot_status_changed`, `telegram_webhook_rejected`,
  `telegram_webhook_parse_failed`, `telegram_poll_failed`,
  `telegram_scam_review_decided`,
  `telegram_automation_review_decided`, `telegram_ingest_compacted`.

## Hard boundaries (unchanged, by construction)

Lawful Bot API only, chats where Ali's bot is administrator. No spam,
forced member adding, mass/fake reporting, artificial
views/reactions, private scraping (no user session/MTProto), unban or
limit bypass. Bot token only from `UNIFIED_TELEGRAM_BOT_TOKEN`
(`model::TOKEN_ENV`) / secure config; webhook secret only from
`UNIFIED_TELEGRAM_WEBHOOK_SECRET`; neither is logged, journaled,
monitored or rendered (`Debug`/`Display` redacted, charset-validated).
Shipped strings are English-only; Persian/Pashto message content is
data — scored in memory, never stored in journal/monitor/queues
(anti-scam phrases stay `encoded_text`-encoded per the english-gate).

## Public API (what the unified binary calls)

```rust
use unified_telegram::ingestion::{
    AutomationApproval, IngestConfig, Ingestor, WebhookReceiver,
    WEBHOOK_SECRET_HEADER,
};
use unified_telegram::{BotApi, BotToken, HttpTransport};

// 1. Construct once per bot (serve startup). Journal lives beside the
//    existing <data_dir>/telegram.json store:
let mut ingestor = Ingestor::open_file(
    format!("{data_dir}/telegram-ingest"),
    engine,                 // AutomationEngine with owner's rules;
                            // keep dry_run: true until proposals reviewed
    IngestConfig::default(),
)?;
let api = BotApi::new(BotToken::from_env()?, HttpTransport::default());

// 2a. Polling mode — one dedicated thread/task per bot, never two
//     pollers (Telegram answers 409). `now` is unix seconds; `sleep`
//     is the binary's scheduler. Loop with max_rounds = usize::MAX
//     and a stop flag, or call poll_once from an existing scheduler.
let outcome = ingestor.poll_loop(&api, usize::MAX, &now_unix, &stop_flag,
                                &mut |d| std::thread::sleep(d))?;

// 2b. Webhook mode instead of polling (Telegram allows only one):
let receiver = WebhookReceiver::from_env()?;   // secret from env only
api.set_webhook("https://<public-host>/telegram/webhook",
                receiver.secret().expose_for_set_webhook())?;
// HTTP route POST /telegram/webhook (NOT admin-token gated; the
// secret header is the authentication, checked before parsing):
match ingestor.handle_webhook(&receiver,
                              headers.get(WEBHOOK_SECRET_HEADER),
                              &raw_body, now_unix()) {
    Ok(_outcome) => 200,   // duplicates included: stop retrying
    Err(e) => e.webhook_http_status(),  // 401 / 400 / 500
}
// Switching back to polling: api.delete_webhook()? first.

// 3. Read surfaces (console tab, CLI, MCP — same data, no secrets):
ingestor.next_offset(); ingestor.stats();
ingestor.analytics().snapshot(chat_id);
ingestor.scam_queue().pending();          // ids, rules, score
ingestor.engine().queue.pending();        // automation proposals
ingestor.pending_join_requests();
ingestor.set_member_count(chat_id, api.get_chat_member_count(chat_id)?)?;

// 4. Human decisions (journal-first; safe across restarts):
ingestor.decide_scam_review(chat_id, message_id, confirm, "owner")?;
match ingestor.approve_automation_review(review_id, "owner", now_unix())? {
    AutomationApproval::ApprovedAction { action, confirmation } =>
        api.moderate(action, &confirmation)?, // only here, only human-approved
    AutomationApproval::ApprovedNoAction => {}
    AutomationApproval::NotPending => {}
}
ingestor.reject_automation_review(review_id, "owner")?;
// Join requests: call the Bot API first, then mark resolved, so a
// crash in between leaves the request pending (safe retry):
api.approve_join_request(chat_id, user_id)?;      // or decline_*
ingestor.resolve_join_request(chat_id, user_id)?;

// 5. Housekeeping: compact on shutdown and periodically (e.g. daily
//    or when journal.jsonl passes a few MB). Backup = copy the
//    telegram-ingest directory while the ingestor is stopped.
ingestor.compact(now_unix())?;
```

Exact coordinator integration points in the current binary:

1. `crates/unified/src/wave10.rs` — construct the ingestor beside the
   existing `<data_dir>/telegram.json` store (`store_path`); the
   ingestion journal directory is `<data_dir>/telegram-ingest/`.
   The wave-10 demo analytics/automation paths
   (`telegram_analytics_json`, automation dry-run) should read from
   `ingestor.analytics()` / queues once polling runs, instead of
   re-deriving from fixtures; `telegram_status_json` gains
   `next_offset`, `stats` and pending counts, and
   `real_telegram_proven` stays `false` until Ali's bot proof below.
2. Serve startup — start exactly one polling thread when
   `UNIFIED_TELEGRAM_BOT_TOKEN` is set (absent token = section idle,
   honest status, no error loop), **or** register the webhook route;
   never both. A 409 from `poll_loop` means a webhook/other poller is
   active: surface it in status/doctor, do not retry.
3. CLI — suggested additions beside the existing `unified telegram …`
   commands: `telegram poll [--once]` (foreground polling),
   `telegram ingest status` (offset/stats/pending counts),
   `telegram join-requests list|approve|decline`,
   `telegram automation review list|approve|reject`,
   `telegram ingest compact`. Token/secret entry stays env/secure
   prompt only — never a CLI argument, never an MCP tool.
4. MCP — read/decide tools mirror the existing `telegram_*` set
   (pending queues, analytics, decisions with the same authorization
   + audit); bot connect and webhook-secret handling are not MCP
   tools.
5. Doctor — checks: token env present (value never shown), journal
   directory writable, offset/pending counts, polling-vs-webhook mode,
   last poll failure cause code from the monitor.

## Mock proof

`tests-live/wave11-telegram/run.sh` (offline, `CARGO_BUILD_JOBS=2`,
workspace `target/`): local mock Bot API over loopback HTTP feeds
clean message / join / spam / scam (Persian + English) / join request
through real `getUpdates` polling; ingestor restarts from its file
journal, polls again (nothing new), rejects a wrong-secret webhook,
dedups a scam webhook replay, accepts one new webhook update. The
harness then runs a **second time** against the same journal and must
change nothing. Monitor events are counted against reality in the
harness; journal + monitor are asserted free of token, secret and
message text. Evidence: `tests-live/wave11-telegram/out/evidence.json`,
`evidence-repeat.json`, `monitor-events.json`, `state/journal.jsonl`.

Unit tests (`cargo test -p unified-telegram`): dedup replay
exactly-once, offset confirm ordering, webhook secret-before-parse,
store-failure atomicity + retry, file restart + torn-tail repair +
human-decision persistence, compaction incl. crash window, analytics
equivalence with direct ingest, edited-message dedup, flood context,
429 backoff / 409 stop, dedup horizon, secret validation/redaction,
journaled automation approval.

## Ready-for-real-bot checklist for Ali

Nothing here needs a token in chat or in a file — ever. If a token is
ever pasted anywhere public, revoke it in BotFather (`/revoke`) and
issue a new one.

1. In Telegram, open **@BotFather** → `/newbot` → choose a name and a
   username ending in `bot`. BotFather shows the token once.
2. Put the token only into the secure route on the machine that runs
   the unified binary: environment variable
   `UNIFIED_TELEGRAM_BOT_TOKEN` (or the secure config prompt when the
   coordinator wires it). Do not send it in chat, do not commit it.
3. Create a private **test group** you own. Add the bot, then promote
   it to **administrator** (grant “Delete messages” and “Ban users”
   only if you want those human-approved actions available). As
   admin the bot receives all group messages; without admin rights,
   BotFather privacy mode (`/setprivacy`) limits what it sees.
4. Register the chat (`unified telegram chats register <chat_id>`)
   and confirm the bot-admin check passes.
5. Start polling (`unified telegram poll`, once wired) **or** webhook
   mode if the binary is reachable over public HTTPS: generate a
   random secret (e.g. 32+ chars of `A-Za-z0-9_-`), set
   `UNIFIED_TELEGRAM_WEBHOOK_SECRET`, and register the webhook.
   Polling needs no public address and is the simpler first proof.
6. From a second account in the test group, send: a normal message,
   a join (add the account), a spammy multi-link message, and a scam
   message (guaranteed-profit wording). Send a join request if the
   group uses approval.
7. Check the review queues: spam/scam must appear as pending flags
   with rule names + score and **no automatic action taken**; confirm
   or dismiss each as the human. Confirm analytics counts and that
   restarting the binary does not duplicate anything.
8. Only then, optionally: confirm one scam flag into a draft report
   and submit it once, truthfully, through Telegram's official
   in-app Report flow. Telegram decides the outcome; no ban is
   guaranteed, and nobody can sell you one.

## Honest unproven

- **Real Telegram**: no live bot, group, polling or webhook delivery
  has been proven — that needs Ali's bot + test group via the secure
  token route (checklist above). Until then this is mock-proven only
  and `real_telegram_proven` must stay `false`.
- Webhook delivery over public HTTPS (TLS termination, Telegram's
  retry timing, secret header through a reverse proxy) is unproven;
  receiver logic is unit/mock-proven only.
- The unified binary does not call this API yet (coordinator wiring,
  points above); CLI/console/MCP surfaces for ingestion are spec here.
- Encrypted token storage remains the store lane's job; ingestion
  reads the token/secret from env only.
- A structurally invalid update (non-positive `update_id`, malformed
  `getUpdates` payload) fails closed and stops polling for operator
  attention rather than being silently skipped; Telegram does not
  send these, and unknown *kinds* are handled without stalling.
- Long-run journal growth is bounded by compaction + dedup retention,
  but decided review history is kept for audit in v0.1 (no retention
  policy yet), and one ingestor serves one bot (multi-bot = one
  ingestor + journal directory per bot).
- Nothing pushed/published; local v0.1 only.
