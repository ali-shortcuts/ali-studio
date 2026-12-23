# Wave 11 — Telegram ingestion mock proof

End-to-end mock proof for `crates/telegram/src/ingestion.rs`: a local
mock Bot API server (loopback HTTP, fake token from the environment,
token path never logged) feeds updates — clean message, join, spam,
scam (Persian + English), join request — through real long polling
(`HttpTransport` + `getUpdates` offset), then the ingestor is dropped
and reopened from its file journal, polled again, and fed webhook
replays (wrong secret rejected, right secret deduped).

`./run.sh` runs the harness **twice** against the same journal
directory: the second process run must change nothing (exactly-once
across restarts). Evidence lands in `out/`:

- `evidence.json` — first run: outcomes, offset sequence seen by the
  mock server, analytics, review-queue contents (ids/scores/rules
  only, no message text), checks.
- `evidence-repeat.json` — second run: same queues/analytics/offset,
  duplicates only.
- `monitor-events.json` — monitor events emitted, compared against
  reality in the harness (counts per operation; no token, no secret,
  no message text).
- `state/journal.jsonl` — the ingestion journal (ids/counts/codes).

Real Telegram proof still needs Ali's own bot + test group with the
token via the secure env route — see `docs/telegram-wave11.md`.
Nothing here bans, reports, approves or declines anything: flags go
to human-review queues only, and a ban is Telegram's decision.
