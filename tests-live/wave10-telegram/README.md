# Wave 10 — Telegram Reporting Center mock harness (lane 16)

Standalone (does not edit workspace `Cargo.toml`/`lib.rs`): includes
`crates/telegram/src/{evidence,reporting}.rs` by path, runs their unit
tests plus a mock flow — Bot API update ingestion → anti-scam flag →
human review → evidence bundle → duplicate warning → status flow →
JSON/Markdown export — and a mock Bot API (`getMe`/`getChat`/
`getChatMemberCount`, fake token, token never logged).

Run: `./run.sh` (offline, capped jobs, workspace `target/`).
Exports land in `out/`. Real Telegram proof (Ali's bot + own test
group, secure token route) is still required before calling this
complete; a ban is Telegram's decision.
