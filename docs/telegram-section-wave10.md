# Telegram section — wave 10 wiring spec (lane 16: Reporting Center)

Native Rust section of Ali Studio / the unified tool. Standalone TMA is
stopped; behaviour spec carried from `tma-platform/docs/DECISION-0.1.md`
and `HANDOFF-TO-ALI-STUDIO.md` (read-only). This lane owns only
`crates/telegram/src/{evidence.rs,reporting.rs}` (standalone modules —
coordinator adds `pub mod evidence; pub mod reporting;` to a new
`crates/telegram/src/lib.rs` and the crate to the workspace),
`tests-live/wave10-telegram/`, and this doc. Deps: `serde`/`serde_json`
(already workspace); `sha2` is not workspace-available, so SHA-256 is
pure-std in `evidence.rs`, pinned by known-answer tests.

## Hard boundaries

- Lawful Telegram **Bot API only**, chats where Ali's bot is admin.
- Excluded, no API exists: mass/fake reporting, spam, forced member
  adding, artificial views/reactions/shares, private-data scraping
  (no user session/MTProto, no phone/online/full member lists),
  unban/limit bypass, identity hiding to evade enforcement.
- A scammer ban is **Telegram's decision**; the tool prepares one
  genuine, evidence-based report for the official route and tracks it.
  No ban is ever guaranteed, in UI copy or anywhere else.
- Bot token: encrypted at rest (coordinator/store lane), never in UI
  storage, logs, monitor file, exports or git. Token-shaped strings are
  redacted on evidence ingestion (`evidence::redact_tokens`).
- Flagging stores rule names + score + chat/message ids only, **never
  full message text**. Human review only; no auto-report/auto-action.
- Product UI/code/docs English-only; Persian/Pashto only as data
  (message quotes, scam-pattern keywords). Version: two-number (v0.1…).

## Model (implemented in this lane)

- `EvidenceBundle`: case id, category (`scam_fraud`, `impersonation`,
  `spam`, `harassment`, `violence`, `pornography`, `copyright`, `other`
  + exact category name), target type (`username|link|chat|user|bot|
  channel`) + normalized target (strip `t.me/`/`@`, lowercase), title,
  description, reporter note, evidence items (kind
  `message_link|quote|note|timestamp`, chat/message/sender ids,
  timestamp, `observed_at`, permalink, text + SHA-256 `text_hash`),
  `bundle_hash` over canonical sorted items; `verify()` detects
  tampering; caps 200 items / 4096 chars text / 2000 chars note.
- Export: `export_json()` / `import_json()` (schema-checked,
  hash-verified) and `export_markdown()` with submission guidance.
- `ReportCase` status machine: `draft → ready → submitted →
  under_review → action_taken | rejected`, plus `ready → draft`.
  Illegal transitions rejected; `ready` requires non-empty verified
  evidence; `submitted` requires naming the official route used.
  Every transition audited in `history` (actor, time, note).
- Duplicate detection (`find_duplicates`): same normalized target, same
  evidence fingerprint, or overlapping message refs → warning list;
  human decides, nothing auto-submits or auto-merges.
- Anti-scam flagging (`flag_message`, score 0–100, threshold ≥40):
  guaranteed profit/سود تضمینی, money doubling/دو برابر, asks
  OTP/seed/رمز یکبار مصرف, send-to-wallet, urgent verification/
  account-suspension lure, support impersonation, gift-card payment,
  suspicious links (shortener/punycode/login lure/raw-IP).
  `ReviewQueue`: ingest → pending → human confirm/dismiss;
  `draft_from_review` creates a **draft** case only, human supplies
  the quote.
- Official-route guidance constant `OFFICIAL_ROUTE_GUIDANCE` shown at
  submission: official in-app Report flow / official abuse channels,
  once and truthfully, Telegram decides, never mass/fake, never pay
  anyone claiming ban/unban power.

## CLI commands (spec for coordinator wiring)

```
telegram bot connect            # token via secure prompt only; getMe; store encrypted
telegram bot list               # no secrets in output
telegram chat register <id|@username>   # getChat + member count + bot-admin check
telegram chat list
telegram events list [--chat <id>] [--limit N]
telegram scam-review list       # pending flags: ids, rules, score (no text)
telegram scam-review confirm <chat_id> <message_id>   # -> prefilled draft
telegram scam-review dismiss <chat_id> <message_id>
telegram report create --target-type <t> --target <v> --category <c> --title <s>
telegram report list [--status <s>]
telegram report show <case_id>
telegram report add-evidence <case_id> --kind <k> [--link <url>] [--quote <text>] [--note <s>]
telegram report status <case_id> <ready|draft|submitted|under_review|action_taken|rejected> [--route <official route>]
telegram report duplicates <case_id>
telegram report export <case_id> --format json|markdown [--out <path>]
telegram report guidance        # prints OFFICIAL_ROUTE_GUIDANCE
```

Mutations require the same admin authorization + audit as other
sections; `report status … submitted` without `--route` fails.

## Console / webchat tab spec

One **Telegram** tab (English UI) with sub-views: Bots (connect/list,
no token ever rendered), Chats (registered, member count, bot
permissions), Events & Scam Flags (pending review queue: chat/message
ids, rules, score, Confirm→draft / Dismiss; no full message text),
Reporting Center (case list with status chips, create/edit draft,
evidence items, duplicate warning banner, status actions gated by the
state machine, Export JSON/Markdown, official-route guidance panel
with the no-guarantee wording). Dashboard summary counts: bots, chats,
events, open reports, pending flags. Any web surface: Argon2id auth,
hashed server-side sessions, httpOnly SameSite cookie (Secure in
prod), CSRF on mutations, login rate limit, security headers,
RBAC-ready roles (per handoff; owned by the web/auth lanes).

## MCP tools spec

Same operations, same authorization/audit, no secret ever returned:
`telegram_bot_list`, `telegram_chat_list`, `telegram_events_list`,
`telegram_scam_review_list`, `telegram_scam_review_decide`,
`telegram_report_create`, `telegram_report_list`,
`telegram_report_show`, `telegram_report_add_evidence`,
`telegram_report_set_status`, `telegram_report_duplicates`,
`telegram_report_export`, `telegram_report_guidance`.
Bot connect (token entry) is **not** an MCP tool — secure prompt only.

## Monitor events (unified monitor file)

`telegram.scam_flag.raised` {chat_id, message_id, score} ·
`telegram.case.transition` {case_id, from, to, at_unix} ·
`telegram.case.duplicate_warned` {case_id, duplicates} ·
`telegram.bundle.exported` {case_id, format}.
Ids/scores/statuses only — never tokens, never full message text.
Coordinator also emits section particles for bot connect/chat
register/webhook errors in the same file, token-free.

## Storage model (for store lane)

Tables: `bots` (encrypted token), `chats`, `events`,
`security_events` (flags), `audit`, `reports`, `report_evidence`,
`jobs` — reference schema in the stopped standalone build
(`tma-platform/backend/app/models.py`, read-only). Retention:
data minimization, Bot-API data the bot legitimately sees only.

## Proof state / unproven

Proven locally by `tests-live/wave10-telegram/run.sh` (offline, capped,
workspace `target/`): unit tests for SHA-256 vectors, bundle
round-trip/tamper, token redaction, state machine legal/illegal,
flagging threshold + human-review-only, duplicates; mock harness
update → flag → review → bundle → duplicate warning → status flow →
JSON/Markdown export; mock Bot API `getMe`/`getChat`/
`getChatMemberCount`. **Unproven:** real Telegram (needs Ali's bot +
own test group via secure token route — never a token in chat/files),
webhook/polling ingestion wiring, encrypted token storage, CLI/webchat/
MCP surfaces (spec only here), persistence. Nothing pushed/published.
