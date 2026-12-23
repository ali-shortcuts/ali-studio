# Telegram depth — wave 16 (lane H)

Native Rust section of the unified tool (v0.1, local only, no GitHub).
This lane owns `crates/telegram/**` and this doc. It does **not** edit
other crates, `dist/` or any report; coordinator wiring points are
listed below.

Wave 13 delivered scheduled automation/analytics/evidence depth,
wave 14 a mock-live end-to-end, wave 15 the CLI ingestion surface.
Wave 16 deepens **analytics, automation and ingestion** together and
proves them in one mock end-to-end over a real file journal.
**Real Telegram is still unproven** — that needs Ali's bot and test
group through the secure token route (checklist in
`docs/telegram-wave13.md`, unchanged).

## Hard boundaries (unchanged, by construction)

Lawful Bot API only, in Ali's own groups/channels where his bot is
administrator. No spam, forced member adding, mass/fake reporting,
artificial views/reactions, private scraping (no user session /
MTProto), unban or limit bypass. **A ban/restriction is Telegram's
decision**, never guaranteed, and in this section it is only ever a
human-approved proposal. The bot token comes only from
`UNIFIED_TELEGRAM_BOT_TOKEN` / secure config and the webhook secret
only from `UNIFIED_TELEGRAM_WEBHOOK_SECRET`; neither is ever logged,
journaled, monitored, rendered or put in chat (a token-shaped
automation keyword is now rejected by rule validation, and the mock
plants a token sentinel in scam text and scans every surface).
Shipped strings are English-only; message content is data in any
language, scored or counted in memory and never stored in
journal/monitor/queues. The evidence Reporting Center is unchanged:
human-confirmed flags become draft cases for Telegram's official
report flow only.

## What was added

### Analytics (`analytics.rs`)

- `Analytics::trend(chat, now)` → `ChatTrend`: current vs prior
  7 UTC days (messages, joins, leaves, net, active senders),
  percent change (`None` when the prior window is zero — never an
  invented percentage), direction (rising/falling/steady/no-data at
  a ±20% band), busiest/quiet UTC hours, an English summary, and
  figure-backed anomaly notes: message/join spike today vs the mean
  of the previous observed days (with absolute floors so tiny chats
  do not flag noise), single-sender dominance ≥50%, link-heavy ≥30%.
- `Analytics::rollup(now)` → `AnalyticsRollup`: all-chat totals,
  busiest chat, and an attention list naming why a chat needs a
  human look (shrinking net-7d, churn ≥10%/30d, link-heavy,
  single-sender dominance). It only points; it never acts.

### Automation (`automation.rs`)

- **Fail-safe rule validation** (`Rule::validate`,
  `AutomationEngine::validate_rules`, bounds `MAX_RULES` /
  `MAX_KEYWORDS_PER_RULE`): zero thresholds
  (`LinkCount(0)`/`Flood(0)`/`SpamScoreAtLeast(0)`), empty or
  oversized keywords, token-shaped keywords, bad ids/chats and
  duplicate (chat, id) pairs are reported in English without ever
  echoing a keyword. `evaluate`/`explain` **skip** invalid rules —
  a broken rule can no longer match every member. The same rule id
  in different chats stays legitimate (the CLI builds one rule set
  per registered chat).
- **Pure explanation** (`AutomationEngine::explain` →
  `RuleExplanation`): every matching rule, the chosen one, invalid
  rules skipped, spam score/signal codes, sender warning count,
  whether the next warning escalates, and an English
  "would …" line. Mutates nothing, so a rule set can be previewed
  before enabling it.
- **Warn escalation** (`warn_escalation_threshold`, 0 = off, the
  default): every Nth warning for the same sender in the same chat
  also queues a *proposed* restriction (`<rule>:escalation`) for
  human review — at most one pending escalation per chat+sender, so
  a flood cannot bury the reviewer. Dry-run counts no warnings and
  queues nothing. Nothing is ever applied automatically.
- **Review-queue aging** (`ReviewQueue::stats`,
  `pending_older_than`, `prune_decided`): pending/approved/rejected,
  pending by proposal kind, oldest pending age, over-24h count;
  decided history can be bounded without ever dropping a pending
  item.

### Ingestion (`ingestion.rs`)

- Escalation proposals are journaled with the update that caused
  them (`IngestRecord::automation_items`, `serde(default)` — older
  journals replay unchanged) and rebuilt exactly once on replay;
  `IngestOutcome::escalation_review_id` and
  `IngestStats::escalation_proposals` surface them.
  `Ingestor::set_warn_escalation_threshold` is configuration, like
  rules/dry-run.
- **Suppressed duplicates surface the existing item**:
  `IngestOutcome::existing_pending_review_id` names the pending
  proposal that already covers the message/sender+rule, and
  `IngestStats::automation_suppressed_duplicates` counts them
  (journaled on the record, replay-identical).
- **Health + pending aging** (`Ingestor::health(now)` →
  `IngestHealth`, `pending_summary(now)`): offset/dedup state,
  stats, per-queue pending counts and oldest ages, over-24h total,
  and figure-backed English warnings (overdue review queue, poll
  failures/rate limits, invalid elements skipped, webhook secret
  rejections, duplicate-majority deliveries suggesting polling and
  webhook are both active). Read-only.

### Mock end-to-end (`mock_depth.rs`, example, integration test)

`run_mock_depth(work_dir)` — 9 deterministic steps over a real file
journal: validation + pure explain (invalid `LinkCount(0)` delete
rule placed first never fires) → 14-day trend with spike anomaly →
warn escalation proposes exactly once across two threshold
crossings → duplicate scam proposal suppressed with the existing
item surfaced → two-chat rollup flags the shrinking/link-heavy chat
→ health/aging two days later → human approves the escalation
(confirmation bound to the proposed restriction) → compact +
restart replay rebuilds identical trend/stats/queues/warnings and
dedups a replay → token-sentinel + text-marker + keyword leak scan
over journal, snapshot, monitor and report.

Run it with:

```sh
CARGO_BUILD_JOBS=2 cargo run -j2 -p unified-telegram \
  --example wave16_depth_mock -- <out-dir>
```

## Public API (what the unified binary calls)

```rust
use unified_telegram::{Analytics, AutomationEngine};

let trend = analytics.trend(chat_id, now);       // ChatTrend, JSON
let rollup = analytics.rollup(now);              // AnalyticsRollup
let problems = engine.validate_rules();          // Vec<String>, English
let preview = engine.explain(&message, &ctx);    // pure, no mutation
engine.warn_escalation_threshold = 3;            // 0 = off (default)
let health = ingestor.health(now);               // IngestHealth
ingestor.set_warn_escalation_threshold(3);
```

Coordinator wiring points (unchanged ownership; this lane did not
touch them):

1. CLI/console/MCP — trend/rollup/health views, rule validation and
   explain preview before saving rules, escalation threshold in
   automation settings. Approval of any proposal stays the explicit
   human step the API already enforces; never MCP-automatable.
2. Serve loop — surface `health().warnings_en` and pending-over-24h
   in status/readiness output; keep exactly one poller or webhook.
3. Existing callers need no changes: new fields are
   `serde(default)`, escalation defaults off, and invalid rules
   previously matching everything are now skipped (a behaviour fix,
   not a break — a `LinkCount(0)` rule was never intended).

## Tests

Baseline before this lane: **82** (77 lib + 3 wave-14 + 2 wave-15),
mock-proven. Wave 16 adds 4 unit tests (analytics trend/rollup,
automation validation/explain, escalation/queue-stats/prune,
ingestion escalation/suppression/health/replay + old-journal parse)
and 2 integration tests (mock-depth end-to-end + determinism).
Final: **88 passed, 0 failed** (81 lib + 3 wave-14 + 2 wave-15 +
2 wave-16) from
`CARGO_BUILD_JOBS=2 cargo test -j2 -p unified-telegram`.
Environment notes: `/tmp` tmpfs was full from parallel lanes, so
the lane ran with `TMPDIR` redirected into
`crates/telegram/target/tmp`, and used an isolated
`CARGO_TARGET_DIR=crates/telegram/target/w16` after the shared
workspace build lock/CPU contention (and a transient compile break
in another lane's crate, fixed by that lane) stalled the shared
target; the mock example report was generated under
`crates/telegram/target/w16-evidence/report.json` (9/9 steps ok).

## Honest unproven

- **Real Telegram**: no live bot, group, polling or webhook delivery
  has been proven — that needs Ali's bot + test group via the secure
  token route. Until then this is mock-proven only and
  `real_telegram_proven` must stay `false`.
- Trend/rollup/health/explain are library surfaces; the unified
  binary does not call them yet (coordinator wiring above).
- Anomaly/attention thresholds are deterministic heuristics over
  observed counts, labelled with their figures; they are prompts
  for a human look, not verdicts about a chat or a person.
- Warn escalation proposes a restriction; executing it still needs
  the human approval + Bot API path, and Telegram decides.
- Nothing pushed/published; local v0.1 only.
