# Licence map — wave 11 additions (patterns only, no copied code)

Checked 2026-12-22 via web search. Extends `docs/research-wave10/
LICENCE-MAP-FA.md` (media/chat/gateway/orchestration/browser) — not repeated
here. Rule unchanged: **pattern yes, code no**; everything reimplemented
natively in Rust. Not legal advice; re-check before any public release
(licences change — RSSHub MIT→AGPL in 2025 is this wave's example).

Verdicts: ✅ pattern free (MIT/Apache/BSD/MPL) · ⚠️ idea only
(GPL/AGPL/source-available — no code, no derivative, no linking) ·
🔌 separate subprocess of user-installed binary only.

## Telegram (new section, no wave-10 coverage)

| Project | Licence | Verdict | Native pattern to implement |
|---|---|---|---|
| grammY | MIT | ✅ | middleware chain, conversations/FSM, rate-limiter transformer, runner for long-polling scale |
| aiogram | MIT | ✅ | routers, FSM storage abstraction, `TelegramRetryAfter` handling |
| Telegraf | MIT | ✅ | scene/session shape (mature, slow-moving — pattern only) |
| python-telegram-bot | LGPL-3.0 | ⚠️ idea only | ConversationHandler shape; no code |
| Telethon (MTProto user client) | MIT | ⛔ excluded by policy, not licence | user-session access is outside our Bot-API-only boundary regardless of licence |
| Telegram Bot API / Bots FAQ (official docs) | docs | ✅ implement to spec | flood limits: ~1 msg/s per chat, 20/min per group, ~30/s bulk; 429 + `parameters.retry_after` must be honoured; paid broadcast exists but is out of scope. Native design: one global token bucket + per-chat/per-group buckets, single sender queue |

## News aggregation

| Project | Licence | Verdict | Native pattern |
|---|---|---|---|
| Miniflux | Apache-2.0 | ✅ | single-binary feed reader, tracker stripping, full-text scraper rules, Google Reader/Fever API compatibility for mobile clients |
| FreshRSS | AGPL-3.0 | ⚠️ idea only | saved searches, per-feed rules, WebSub push, extension points — behaviour from public docs only |
| RSSHub | AGPL-3.0 (was MIT, changed 2025) | ⚠️ idea only | route-per-source feed generation concept; never bundle routes/code |

## Scanner / monitoring (defensive only)

| Project | Licence | Verdict | Native pattern |
|---|---|---|---|
| Mozilla HTTP Observatory | MPL-2.0 (old repo deprecated; MDN replacement) | ✅ pattern | header grading rubric shape (CSP/HSTS/SRI tests), score caps |
| testssl.sh | GPL-2.0 | ⚠️ idea only | check taxonomy breadth (protocols/ciphers/FS/cert/headers), severity-rated machine-readable output; no code, no bundled script |
| SSLyze | AGPL | ⚠️ idea only | pass/fail against Mozilla TLS profiles as a baseline concept |
| Uptime Kuma | MIT | ✅ | monitor types, status pages, notification-channel abstraction |
| Gatus | Apache-2.0 | ✅ | config-as-code endpoints, condition language (status/body/response-time/cert-expiry), alert providers |

## Gateway / orchestration / memory / eval

| Project | Licence | Verdict | Native pattern |
|---|---|---|---|
| GPTCache | MIT (largely dormant; README: no new API/model support) | ✅ pattern, with caution | exact-match cache first; semantic cache only opt-in with measured false-hit rate — similar ≠ same question |
| promptfoo | MIT (now part of OpenAI, still MIT per project) | ✅ | declarative eval matrix (prompts × providers × assertions), red-team plugin categories, CI exit-code gate — native eval harness, no dependency |
| sqlite-vec | MIT OR Apache-2.0 dual (pre-v1, brute-force kNN) | ✅ pattern / possible dependency after review | single-file vector store beside relational data, metadata/partition columns; note pre-v1 breaking-change risk |
| A2A protocol | Apache-2.0 (Linux Foundation) | ✅ implement to spec | Agent Card discovery, task/message/artifact model as gateway's 6th surface |
| MCP spec | MIT → Apache-2.0 transition (AAIF) | ✅ implement to spec | version negotiation, resources/prompts/elicitation (already partially in tree) |

## Sources (checked 2026-12-22)

- Telegram frameworks/licences: https://github.com/aiogram/aiogram ·
  https://botnetwork.tech/best/telegram-bot-libraries/
- Telegram flood limits: https://hotbots.online/guides/telegram-bot-rate-limits/ ·
  https://livops.dev/en/guides/error-telegram-429-too-many-requests
  (both summarising Telegram's official Bots FAQ / Bot API reference)
- News: https://selfhostindex.com/compare/freshrss-vs-miniflux/ ·
  https://opensaurus.org/category/rss-readers/ (FreshRSS/RSSHub AGPL-3.0,
  Miniflux Apache-2.0)
- Scanner: https://github.com/mozilla/http-observatory (MPL-2.0, deprecated) ·
  testssl.sh GPL-2.0 and SSLyze AGPL via https://nhimg.org/testssl-and-sslyze-tls-scanning-guide
- Monitoring: https://www.macrostack.net/compare/gatus-vs-uptime-kuma
  (Uptime Kuma MIT, Gatus Apache-2.0)
- Cache/eval/memory: https://github.com/zilliztech/GPTCache (MIT) ·
  promptfoo MIT via https://opensourcealternative.dev/tools/promptfoo/ ·
  sqlite-vec dual MIT/Apache via https://whichdb.com/sqlite-vec
- Protocols: https://agentscamp.com/guides/mcp/agent-protocol-stack-mcp-acp-a2a-ag-ui-a2ui
  (A2A Apache-2.0; MCP MIT→Apache-2.0 transition)
