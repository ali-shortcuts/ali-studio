# Telegram depth — wave 13 (lane E)

Native Rust section of the unified tool (v0.1, local only, no GitHub).
This lane owns `crates/telegram/**`, this doc and
`evidence/telegram-wave13/`. It does **not** edit `crates/unified`,
`dist/` or other lanes; coordinator wiring points are listed below.

Wave 12 delivered readiness hardening (backoff, offset recovery,
429 `retry_after`, readiness self-check), 60 tests mock-proven.
Wave 13 is depth: scheduled automation with human approval, member
analytics within Bot API limits, report-bundle completeness,
proactive flood control, wider update-type coverage, and adversarial
mock tests (duplicate flood, out-of-order, malformed batch elements).
**Real Telegram is still unproven** — that needs Ali's bot and test
group through the secure token route (updated checklist below).

## Hard boundaries (unchanged, by construction)

Lawful Bot API only, in Ali's own groups/channels where his bot is
administrator. No spam, forced member adding, mass/fake reporting,
artificial views/reactions, private scraping (no user session /
MTProto), unban or limit bypass. **A ban is Telegram's decision**,
never guaranteed. Scheduled sends are owner-written, one registered
chat per rule, hourly floor, human-approved per occurrence — there
is no bulk/unsolicited path. Reaction/poll/callback data is counted
in aggregate only; nothing creates engagement. The bot token comes
only from `UNIFIED_TELEGRAM_BOT_TOKEN` / secure config and the
webhook secret only from `UNIFIED_TELEGRAM_WEBHOOK_SECRET`; neither
is ever logged, journaled, monitored, rendered or put in chat
(scheduled announcement text containing a token-shaped string is
rejected at rule creation). Shipped strings are English-only;
message/poll/callback content is data in any language, scored or
counted in memory and never stored in journal/monitor/queues.

## Capability count before / after

Counted the same way both sides: distinct named user-facing
capabilities of the section (not lines, not tests).

| Wave 12 (24) | Wave 13 additions (26) |
|---|---|
| getMe, getChat, member count, administrators, getChatMember/is-member, send, delete, human-gated restrict/ban/unban, long polling, webhook + secret, invite link, approve/decline join, set/delete webhook, webhook-info/readiness, exactly-once dedup + journal, offset recovery + backoff + 429 handling, basic analytics (joins/leaves/messages/hour/top talkers), anti-spam scoring, automation rules + dry-run + review queue, anti-scam flag queue, evidence bundle hash/export/import, reporting case machine + duplicate detection, register-chat capability notes, monitor events + token redaction | scheduled rules (once/interval/daily/weekly), occurrence propose/approve/reject/expire, exactly-once scheduled execution + persisted state, announcement action, pin/unpin action + API, analytics-digest action, member-count-snapshot action, proactive send flood guard, tolerant malformed-batch parsing, edited-channel-post updates, message-reaction updates, reaction-count updates, callback-query updates + answer API, poll updates, poll-answer attribution, service-message classification, media/bot/human/anonymous mix, daily buckets with bounded retention, member-count history + growth, windowed insights (7d/30d, churn, active ratio, sender-retention proxy), daily CSV export, evidence completeness report, evidence merge, strict evidence import/validation, local request validation, per-kind ingestion counters |

**24 → 50 capabilities (2.08×)**, tests **60 → 72**, all mock-proven.

## What was added

### Scheduled automation with human approval (`schedule.rs`, new)

- `ScheduleRule`: one chat, one action (`Announcement`, `PinMessage`,
  `AnalyticsDigest`, `MemberCountSnapshot`), recurrence `Once` /
  `Interval` / `Daily` / `Weekly` (UTC), optional expiry and
  occurrence cap, `catch_up_once` opt-in. Validation rejects empty/
  oversized/token-bearing announcement text, bad bounds, >200 rules.
- A due slot only **proposes** an `Occurrence` (deterministic id
  `rule@slot`): re-running, clock skew, restart or state import can
  never duplicate it. Missed slots never burst — they collapse to at
  most the latest slot, and a stale latest slot is proposed only
  when the rule opted into one catch-up. Send
  actions have a **one-hour interval floor** whatever the rule says.
- Nothing executes without a human approving that exact occurrence
  (the occurrence snapshots the rule, so later edits cannot change
  what was approved). Approval expires after 1 h; stale proposals
  expire after 7 days. Execution is exactly-once (`Executed` refuses
  re-execution), passes the flood guard (defer, never burst) and
  429-only retry; a failed/unknown-outcome execution is terminal and
  needs a fresh human-approved slot — never auto-retried.
- State persists via `export_state`/`import_state` (serde; import
  dedups occurrence ids and revalidates rules). This module owns no
  files and no token; the binary stores the state.

### Flood control (`bot_api.rs`)

- `SendRateLimiter`: proactive guard at Telegram's published send
  limits (~1/s per chat, 20/min per group, 30/s global). `check`
  returns the wait; callers defer. It only ever slows the owner's
  own bot down — complementing, never bypassing, 429 handling.
- Local validation sends nothing on empty/oversized text (>4096),
  bad pin/callback (>200 chars) or invite-link bounds
  (`ApiError::InvalidRequest`, non-retryable, stable cause code).
- New API calls: `pin_chat_message`, `unpin_chat_message`,
  `answer_callback_query`. `ALLOWED_UPDATES` is now one shared list
  for `getUpdates`/`setWebhook`.

### Update-type coverage + malformed batches (`model.rs`, `ingestion.rs`, `bot_api.rs`)

- Six new kinds routed exactly once like the existing six:
  `edited_channel_post` (scored — an edit can turn a clean post into
  a scam), `message_reaction`, `message_reaction_count`,
  `callback_query` (payload `data` never stored), `poll`,
  `poll_answer` (attributed to the tracked poll's chat, since the
  Bot API payload carries no chat). Per-kind counters in
  `IngestStats` are journal-replay-safe.
- **Service messages** (pin/title/photo/migration/topic/auto-delete
  notices) are classified as service events: never spam-scored,
  never counted as member messages. Media kind and
  bot/human/anonymous sender mix are counted (presence only).
- **Tolerant `getUpdates` parsing** (`get_updates_batch`): one
  structurally malformed element (missing chat, wrong types, future
  shape) no longer stalls the stream or loses the valid updates
  around it. Malformed elements are counted/monitored and confirmed
  away after the valid batch commits, with a bounded offset jump;
  after a restart they are redelivered and skipped again — never a
  stall, never a duplicate route. Strict `get_updates` is unchanged
  for existing callers.

### Member analytics depth (`analytics.rs`)

Within Bot API limits, counts/ids only, bounded retention:

- Daily UTC buckets (messages/joins/leaves/join-requests/edits/
  channel posts/reactions/links/forwards/active senders), 180-day
  retention; member-count history (512 snapshots, timestamped via
  `set_member_count_at`, journaled through ingestion).
- `insights(chat, now)`: 7d/30d messages/joins/leaves/net, growth %
  over history, churn %, active-sender ratio, new vs returning
  senders, observed-sender retention proxy, peak hour, busiest day,
  link/forward/edit ratios — with explicit English `limits_en`
  (no member list, phone numbers or online status exist in the Bot
  API; silent members are invisible; retention is a sender proxy).
- Reaction/callback/poll/media/service counters, top-sender share,
  daily CSV export. Direct `Analytics::ingest` and journaled
  ingestion counting are proven identical on the same stream.
  Wave-11/12 journals and snapshots still load (all new fields
  `serde(default)`).

### Report-bundle completeness (`evidence.rs`, `reporting.rs`)

- `EvidenceBundle::completeness()`: itemized hard/soft checks with
  English guidance (evidence present, hash verified, target named,
  exact category, message located, sender identified, pattern,
  permalink, title/description/note, plausible timestamps, plus
  category-specific checks for scam/impersonation/copyright),
  score %, missing list, `ready_to_submit`.
- Reporting `Ready` transition now requires the hard completeness
  checks, not merely non-empty evidence.
- `merge()` combines bundles for the same target+category with
  dedup and conflict refusal; `validate_strict()` flags empty text,
  zero ids, token-shaped leftovers, future items, non-t.me links.
- Import can no longer bypass constructor caps: oversized,
  duplicate-item or empty-case bundles are rejected on import.

## Public API (what the unified binary calls)

```rust
use unified_telegram::schedule::{Schedule, ScheduleRule, ScheduledAction, Recurrence};
use unified_telegram::{Analytics, SendRateLimiter};

// Persist `schedule.export_state()` in the telegram store; on start
// `Schedule::import_state(state)`. On a timer:
for occ in schedule.propose_due(now) {
    // show in review queue; human calls schedule.approve(&occ.id, "owner", now)
}
let outcome = schedule.execute(&api, &occ_id, now, Some(&mut analytics),
                               &mut |d| std::thread::sleep(d));
// ExecuteOutcome::Deferred { retry_at_unix } -> retry then, still approved.

// Analytics surfaces:
let insights = analytics.insights(chat_id, now);      // JSON-serializable
let csv = analytics.export_daily_csv(chat_id);

// Reporting surfaces:
let report = bundle.completeness();                   // score + missing_en
```

Coordinator wiring points (unchanged ownership; this lane did not
touch them):

1. CLI/console/MCP — schedule rule CRUD + pending-occurrence review
   (approve/reject/execute), analytics insights/CSV, bundle
   completeness in the report view. Bot connect, secret handling
   and occurrence approval are never MCP-automatable without the
   human step the API already enforces.
2. Serve loop — call `propose_due` on a timer (e.g. every minute),
   execute only approved occurrences, persist state after each
   transition; keep exactly one poller or webhook, never both.
3. Registering a chat should also seed `set_member_count_at` so
   growth history starts at registration.
4. One compile fix in `crates/unified/src/wave10.rs`: the `Message`
   struct literal there needs `..Default::default()` (wave 13 added
   media/service fields; `Message: Default` is provided). This lane
   may not edit that crate.

## Tests

`CARGO_BUILD_JOBS=1 cargo test -j1 -p unified-telegram`:
**72 passed, 0 failed** (wave-12 baseline 60; +12 wave-13).
New adversarial/depth coverage: malformed batch elements interleaved
with valid updates + a 50× duplicate flood (valid process, malformed
confirmed away, offset exact, next poll clean); six new update kinds
out of order with full replay (exactly-once, service notice unscored,
callback data absent from journal, direct vs ingested analytics
identical); member-count history journal replay; schedule
propose/approve/execute exactly-once across state round-trip,
unapproved sends nothing, missed slots never burst (one catch-up
max), approval expiry, flood-guard deferral + 429 `retry_after`
honoured, token-bearing announcement rejected; rate-limiter
per-chat/minute/global caps; local validation sends nothing;
analytics daily buckets/insights/history/CSV + wave-12 state compat;
evidence completeness/merge/conflict/strict-import. Evidence in
`evidence/telegram-wave13/`.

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
   to **administrator** (grant "Delete messages", "Ban users" and
   "Pin messages" only if you want those human-approved actions
   available). As admin the bot receives all group messages and
   reaction updates; without admin rights, BotFather privacy mode
   (`/setprivacy`) limits what it sees.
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
   Never run both at once. Note the wider `allowed_updates` list:
   re-register an existing webhook so reaction/callback/poll
   updates are delivered.
6. From a second account in the test group, send: a normal message,
   a join (add the account), a spammy multi-link message, a scam
   message (guaranteed-profit wording), an edited message that
   becomes scammy, a reaction, and a poll vote on a bot-sent
   non-anonymous poll. Pin a message. Send a join request if the
   group uses approval.
7. Check the review queues, analytics insights and readiness again:
   spam/scam must appear as pending flags with rule names + score
   and **no automatic action taken**; the pin must count as a
   service event, not a message; reaction/poll counts must move.
   Confirm or dismiss each flag as the human. Restart the binary:
   nothing duplicates (offset/dedup), member-count history and
   daily buckets survive.
8. Create one scheduled announcement rule due in a few minutes:
   confirm it only *proposes*, approve it as the human, and confirm
   exactly one message arrives; create a second and reject it —
   nothing may arrive.
9. Only then, optionally: confirm one scam flag into a draft report,
   check its completeness report, and submit it once, truthfully,
   through Telegram's official in-app Report flow. Telegram decides
   the outcome; no ban is guaranteed, and nobody can sell you one.
10. Report back what the readiness verdict, queues, insights and
    scheduled occurrence showed. Only after this passes on the real
    bot may `real_telegram_proven` become `true`.

## Honest unproven

- **Real Telegram**: no live bot, group, polling or webhook delivery
  has been proven — that needs Ali's bot + test group via the secure
  token route (checklist above). Until then this is mock-proven
  only and `real_telegram_proven` must stay `false`.
- Reaction delivery requires the bot to be administrator and the
  kind listed in `allowed_updates`; poll answers only for
  non-anonymous polls the bot sent. Both are handled per the Bot
  API contract and mock-proven, not live-proven.
- Real flood-control behaviour (actual 429 timing/`retry_after`,
  per-chat send limits) is handled per contract + proactive guard
  and mock-proven, not live-proven.
- The unified binary does not call the schedule/insights/
  completeness APIs yet (coordinator wiring above); library APIs
  and mock behaviour are real and tested.
- Schedule state persistence is the caller's store (serde state
  provided); encrypted token storage remains the store lane's job.
- Decided review/occurrence history is kept bounded for audit in
  v0.1; one ingestor serves one bot.
- Nothing pushed/published; local v0.1 only.
