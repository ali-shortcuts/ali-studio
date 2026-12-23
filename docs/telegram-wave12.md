# Telegram readiness — wave 12 (lane 6)

Native Rust section of the unified tool (v0.1, local only, no GitHub).
This lane owns `crates/telegram/**` and this doc. It does **not** edit
`crates/unified`, `dist/` or the FA build report; the coordinator
wires the public API below into the binary.

Wave 11 delivered exactly-once long-polling + webhook ingestion with a
crash-safe journal and human-review queues, mock-proven. Wave 12 is
readiness hardening for the first real bot: backoff, offset recovery,
duplicate/out-of-order handling, 429 `retry_after` handling, and a
readiness self-check command output (mock-proven). **Real Telegram is
still unproven** — that needs Ali's bot and test group through the
secure token route (updated checklist below).

## Hard boundaries (unchanged, by construction)

Lawful Bot API only, in Ali's own groups/channels where his bot is
administrator. Member analytics only within Bot API limits (no member
lists, phone numbers or online status exist there, none are faked).
Automation runs with dry-run + human approval; anti-spam/anti-scam
flags queue for human review; the Reporting Center is evidence-based
drafts for Telegram's official flow. No spam, forced member adding,
mass/fake reporting, artificial views/reactions, private scraping
(no user session/MTProto), unban or limit bypass. **A ban is
Telegram's decision**, never guaranteed. The bot token comes only
from `UNIFIED_TELEGRAM_BOT_TOKEN` / secure config and the webhook
secret only from `UNIFIED_TELEGRAM_WEBHOOK_SECRET`; neither is ever
logged, journaled, monitored, rendered or put in chat. Shipped
strings are English-only; message content is data in any language,
scored in memory and never stored in journal/monitor/queues.

## What was hardened

### Backoff and 429 rate-limit handling (`bot_api.rs`, `ingestion.rs`)

- `BackoffPolicy` (default base 1 s, cap 60 s, max `retry_after`
  3600 s; configurable via `IngestConfig::backoff`): a 429 waits
  Telegram's **full** `retry_after` — the wave-11 300 s clamp could
  retry *before* the stated flood wait expired. The only bound is
  `max_retry_after`, after which the next attempt earns a fresh 429
  with a fresh wait. Transport/5xx failures grow exponentially with
  up to +25% jitter (jitter only lengthens). Non-retryable failures
  (401, 403, 409) get no delay: polling stops and surfaces them.
- `poll_loop` sleeps in interruptible chunks of at most 5 s, so a
  long flood wait never parks shutdown; stopping mid-wait returns
  totals so far with the offset at the last committed update.
  `PollLoopOutcome` now reports `rate_limited`, `invalid_skipped`
  and `backoff_secs_total`; `IngestStats` counts `rate_limited_polls`.
- `retry_after` is read from `parameters.retry_after`, falling back
  to the description text ("retry after 42") when only that carries
  it. The HTTP layer now parses the status line and `Retry-After`
  header: a bare HTTP 429/5xx with no JSON envelope classifies as
  retryable flood/server error instead of a non-retryable
  "malformed" that used to stop polling. Responses are capped at
  16 MiB so a broken endpoint cannot exhaust memory.
- `BotApi::with_rate_limit_retry(max_attempts, policy, sleep, op)`
  retries **only** explicit 429s (Telegram rejected the request
  before executing it, so a retry cannot duplicate a send or
  moderation effect), honours `retry_after`, and clamps attempts to
  1..=10. Transport failures are never blind-retried: their outcome
  is unknown. `MockTransport::expect_rate_limited` scripts flood
  rejections in tests.
- `getUpdates` now sends an explicit `limit: 100` (Bot API maximum).

### Offset recovery, duplicates, out-of-order (`ingestion.rs`)

- **Offset recovery on open**: the persisted offset is a hint, never
  trusted below what the dedup set + pruned horizon prove was
  committed. A rewound snapshot (older build, torn compaction,
  tampering) is repaired forward-only and emits
  `telegram_offset_recovered` (ids/counts only). Snapshot ids are
  sanitized to positive values. `Ingestor::recover_offset()` is
  public and idempotent for doctor surfaces; it never rewinds.
- **Out-of-order late arrivals**: a never-seen update below the
  current offset (webhook reordering, replay) is routed exactly once
  like any other, flagged `out_of_order` in `IngestOutcome`, counted
  in `IngestStats::out_of_order`, and the offset never rewinds for
  it. Its replay is a plain duplicate.
- **Gaps** between the offset and a new update are counted
  (`gaps_observed`) for readiness visibility but never block
  confirmation: `allowed_updates` filtering makes gaps normal, and
  holding the offset at a filtered id would redeliver the same batch
  forever and starve newer updates.
- **Batch normalization** in `poll_once`: disorder is measured as
  received (`PollOutcome::batch_disorder`), the batch is sorted into
  `update_id` order, in-batch duplicates dedup, and structurally
  invalid elements (`update_id <= 0`) are skipped + counted +
  monitored (`invalid_skipped`) instead of stalling the whole
  stream; valid updates after them still commit and the advancing
  offset confirms the invalid element away. A store failure still
  stops the batch mid-way with earlier updates committed.
- Wave-11 snapshots still load: every new `IngestStats` /
  `IngestOutcome` / `PollOutcome` field is `serde(default)`.

### Readiness self-check (`readiness.rs`, new)

`readiness_report(api, ingestor, inputs) -> ReadinessReport` —
read-only checks, each `pass`/`warn`/`fail`/`unknown` with an
English detail and next step:

1. Token presence (boolean only; the value never enters the report).
2. Bot identity via `getMe` (401 → BotFather revoke guidance,
   429 → warn with the wait, non-bot account → fail).
3. Delivery-mode conflict via `getWebhookInfo`: webhook registered
   + polling mode = fail (the classic 409 trap), pending backlog
   and last delivery error surfaced as warnings. The webhook URL is
   **never** exposed (`WebhookInfo` carries presence/counts only —
   URLs can embed secret path segments).
4. Webhook-secret presence (required in webhook mode only).
5. Journal-directory writability probe (creates the directory like
   `FileStore`, writes and removes one probe file).
6. Ingestion state: next offset, processed/duplicates, dedup
   retained; human-review backlog (scam/automation/join) as warn.
7. Automation safety: dry-run on = pass, off = warn (destructive
   actions still need human confirmation either way).
8. Bot-admin status per registered chat (capped at 20 checks).
9. Human-review boundaries and honest proof state, always present.

Verdict: `ready_for_real_bot_test` / `ready_with_warnings` /
`not_ready`, with `exit_code()` 0/0/2, `render_text()` command
output and `to_json()`. `real_telegram_proven` is always `false`
from this module. `ReadinessInputs::from_env(...)` probes token/
secret presence without exposing values. `mock_readiness_report()`
is a fully offline sample run (scripted `getMe`/`getWebhookInfo`/
`getChatMember`, in-memory ingestor with one clean message and one
scam flag queued for human review, temp journal probe removed
afterwards) for `telegram readiness --mock`, demos and tests.

Exact mock command output (from the test, `--nocapture`):

```text
Telegram readiness self-check (v0.1, mock run)
Mode: polling
Bot: @guard_bot
Next polling offset: 3
Pending human review: 1 scam, 0 automation, 0 join requests

[ok]   Bot token: present via secure route (UNIFIED_TELEGRAM_BOT_TOKEN); value never shown
[ok]   Bot identity (getMe): bot id 777, @guard_bot
[ok]   Delivery mode: delivery mode consistent (webhook inactive)
[ok]   Webhook secret: not required for polling mode
[ok]   Ingestion journal: journal directory is writable (exactly-once commit path available)
[ok]   Ingestion state: next_offset 3, 2 processed, 0 duplicates deduped, 2 dedup ids retained
[warn] Human review backlog: 1 scam, 0 automation, 0 join requests awaiting a human
       Next: Review them in the queue; nothing was auto-banned, auto-reported or auto-approved.
[ok]   Automation safety: dry-run on, 0 rule(s); proposals queue for human review
[ok]   Bot admin in chat: chat -1001: bot is administrator
[ok]   Human-review boundaries: no auto-ban, auto-report or auto-approve path; evidence drafts only, ban is Telegram's decision
[?]    Real Telegram proof: mock-proven only; no real bot has been connected
       Next: Follow the wave-12 real-bot checklist; keep real_telegram_proven false until it passes.

Verdict: ready_with_warnings (9 pass, 1 warn, 0 fail, 1 unknown)
Real Telegram proven: no (needs the owner's bot and test group; token only via the secure environment route, never in chat)
Boundaries: lawful Bot API only, own chats where the bot is admin, human review before any destructive or reporting action; a ban is Telegram's decision.
```

## Public API (what the unified binary calls)

```rust
use unified_telegram::readiness::{
    mock_readiness_report, readiness_report, ReadinessInputs, ReadinessMode,
};
use unified_telegram::{BackoffPolicy, BotApi, BotToken, HttpTransport};

// `unified telegram readiness --mock` (offline sample output):
println!("{}", mock_readiness_report().render_text());

// `unified telegram readiness [--json]` (real check; token/secret
// presence probed from env, values never shown). Build the API
// client only when the token exists, otherwise pass None and the
// report says so honestly instead of erroring:
let inputs = ReadinessInputs::from_env(
    ReadinessMode::Polling,
    Some(format!("{data_dir}/telegram-ingest").into()),
    registered_chat_ids,
);
let api = BotToken::from_env().ok()
    .map(|token| BotApi::new(token, HttpTransport::default()));
let report = readiness_report(api.as_ref(), Some(&ingestor), &inputs);
if json { println!("{}", report.to_json()) } else { print!("{}", report.render_text()) }
std::process::exit(report.exit_code());

// Flood-safe single calls (send/announce paths): retries only 429.
let sent = api.with_rate_limit_retry(3, &BackoffPolicy::default(),
    &mut |d| std::thread::sleep(d),
    |a| a.send_message(chat_id, text))?;
```

Coordinator wiring points (unchanged ownership; this lane did not
touch them):

1. CLI — add `telegram readiness [--mock] [--json]` beside the
   existing `unified telegram …` commands, plus the wave-11
   suggestions (`telegram poll [--once]`, `telegram ingest status`,
   review-queue commands). Readiness exit code 2 = not ready.
2. Serve startup / doctor — run the readiness check at startup when
   a token is configured and surface verdict + failing check ids in
   status/doctor; `real_telegram_proven` stays `false` until the
   checklist below passes on Ali's bot.
3. Polling thread — `poll_loop` already backs off correctly; keep
   exactly one poller (or webhook, never both). A 409 in readiness
   or polling means mode conflict: surface it, do not retry.
4. Console/MCP — mirror the report JSON (ids/counts/codes only);
   bot connect and secret handling are never MCP tools.

## Tests

`CARGO_BUILD_JOBS=1 cargo test -p unified-telegram`:
**60 passed, 0 failed** (wave-11 baseline 45; +15 wave-12). New
coverage: backoff honours full `retry_after` and bounds exponential
growth/jitter, `retry_after` description fallback, 429-only retry
(transport never retried, attempts bounded), webhook-info URL
redaction, bare HTTP 429 + `Retry-After` header over a loopback
mock server, out-of-order late arrival exactly-once with monotonic
offset, poll-batch disorder/duplicate/invalid normalization,
offset recovery from a rewound snapshot, long flood wait
interruptible by stop with no early retry, wave-11 snapshot stats
compatibility, and readiness mock/conflict/401/429/webhook-secret/
admin/unknown reports with no token, URL or message-text leakage.
Only warning is the pre-existing rustls deprecation.

## Updated ready-for-real-bot checklist for Ali

Nothing here needs a token in chat or in a file — ever. If a token
is ever pasted anywhere public, revoke it in BotFather (`/revoke`)
and issue a new one.

1. In Telegram, open **@BotFather** → `/newbot` → choose a name and
   a username ending in `bot`. BotFather shows the token once.
2. Put the token only into the secure route on the machine that runs
   the unified binary: environment variable
   `UNIFIED_TELEGRAM_BOT_TOKEN` (or the secure config prompt when
   wired). Do not send it in chat, do not commit it.
3. Create a private **test group** you own. Add the bot, promote it
   to **administrator** (grant "Delete messages" and "Ban users"
   only if you want those human-approved actions available). As
   admin the bot receives all group messages; without admin rights,
   BotFather privacy mode (`/setprivacy`) limits what it sees.
4. Register the chat and run the readiness self-check
   (`unified telegram readiness`, once wired; `--mock` shows the
   output shape offline first). Fix every `[fail]` line before
   polling: token, bot identity, delivery-mode conflict (an active
   webhook makes polling fail with 409), journal writability,
   bot-admin status.
5. Start polling (simpler first proof; no public address needed)
   **or** webhook mode if the binary is reachable over public
   HTTPS: generate a random secret (32+ chars of `A-Za-z0-9_-`),
   set `UNIFIED_TELEGRAM_WEBHOOK_SECRET`, register the webhook.
   Never run both at once.
6. From a second account in the test group, send: a normal message,
   a join (add the account), a spammy multi-link message, and a
   scam message (guaranteed-profit wording). Send a join request if
   the group uses approval.
7. Check the review queues and readiness output again: spam/scam
   must appear as pending flags with rule names + score and **no
   automatic action taken**; confirm or dismiss each as the human.
   Confirm analytics counts, that restarting the binary duplicates
   nothing (offset/dedup), and that a second readiness run shows
   the advanced offset.
8. Only then, optionally: confirm one scam flag into a draft report
   and submit it once, truthfully, through Telegram's official
   in-app Report flow. Telegram decides the outcome; no ban is
   guaranteed, and nobody can sell you one.
9. Report back what the readiness verdict and queues showed. Only
   after this passes on the real bot may `real_telegram_proven`
   become `true`.

## Honest unproven

- **Real Telegram**: no live bot, group, polling or webhook delivery
  has been proven — that needs Ali's bot + test group via the secure
  token route (checklist above). Until then this is mock-proven only
  and `real_telegram_proven` must stay `false`.
- Webhook delivery over public HTTPS (TLS termination, Telegram's
  retry timing, secret header through a reverse proxy) is unproven;
  receiver logic is unit/mock-proven only.
- Real flood-control behaviour (actual 429 timing/`retry_after`
  values from Telegram, per-chat send limits) is handled per the
  Bot API contract and mock-proven, not live-proven.
- The unified binary does not call the readiness/ingestion API yet
  (coordinator wiring above); CLI/console/MCP surfaces are spec
  here, the library API and mock output are real and tested.
- Encrypted token storage remains the store lane's job; this crate
  reads token/secret from env only.
- Decided review history is kept for audit in v0.1 (no retention
  policy yet); one ingestor serves one bot.
- Nothing pushed/published; local v0.1 only.
