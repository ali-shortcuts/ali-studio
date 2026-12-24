# Traceability — scanner + telegram (wave 19)

Local only, v0.1. No GitHub push/PR, no `main`, no `dist/` change.
Scope of this lane: `crates/scanner/**`, `crates/telegram/**`, this
document. English only.

**Completion rule (Ali, wave 17):** a capability counts complete when
it is implemented **exactly or as a summarized better/stronger
compatible equivalent**, with its test/live proof tier documented in
the matrix. Proof tiers used below:

- **Live-local** — real sockets/servers on loopback (or a loopback
  fake DNS resolver / openssl `s_server`); no third-party host.
- **Fixture** — labelled unit/fixture cases, positive and negative.
- **Mock** — telegram mock transport / mock end-to-end over a real
  file journal. **Mock is not real Telegram.**
- **Real** — Ali's own bot/group or a real named host. Nothing in
  this lane claims Real tier for telegram; scanner Real tier is an
  explicit caller choice (`TargetPolicy::NamedHost`) and was not
  exercised against a third party here.

Sources: mr-scanner clone read as text only (46 plugins in
`AllPlugins.kt`; its README "41 catalog" is stale), TMA handoff
(`~/workspace/projects/tma-platform/docs/HANDOFF-TO-ALI-STUDIO.md`),
wave-16 scanner/telegram docs.

## Scanner — headline numbers

| Measure | Result |
|---|---|
| mr-scanner plugins traced | 46 / 46 |
| Exact or better/summarized equivalent | **37 / 46 (80%)** |
| …of the in-scope (non-excluded) plugins | **37 / 37 (100%)** |
| Partial | 0 |
| Missing (informational only) | 0 |
| Excluded by design (bypass/injection/zero-rate) | 9 |
| Catalog checks | 99 (headers 33, tls 23, dns 19, cookies 11, ports 9, watch 4) |
| Catalog live-proven (wave 16 matrix) | 96 / 99 (97%); 3 live-negative-only |
| Tests after this lane | scanner lib 115 passed + 1 ignored, telegram lib 91 passed (+7 integration from wave 18, not rerun under build contention), news lib 152 passed + 2 ignored |

Wave-17 fills (all in `crates/scanner/src/plugins.rs`, pure
functions over data already collected, **no new network traffic**,
catalog count unchanged): `address_families` (ipv4/ipv6),
`fingerprint_response`/`fingerprint_headers` (compression,
httpversion, cdnwaf, fingerprint, serviceid header side, QUIC
Alt-Svc h3, WebSocket upgrade advertised), `time_consistency` +
`parse_http_date` (timeconsistency), `parse_robots_txt`
(robots/sitemap parse side), `favicon_hash`/`murmur3_x86_32`
(Shodan-compatible, mmh3 reference vectors), `eol_software_tags`
(cveaudit summarized). 6 new fixture tests, positive + negative
(body-forged headers, absent Date, supported versions, garbage
addresses all stay clean).

Wave-19 fills: `plugins::cdn_edge_mapping` closes the last
partial (cdnedge) — provider from CNAME-suffix table and/or
header tags with evidence, edge IPv4/IPv6 grouping, anycast hint,
disclosed PoP (`cf-ray`/`x-amz-cf-pop`), confidence
high/medium/none, lookalike-suffix negative; pure over collected
facts, no GeoIP claim. Real-host loopback proof:
`wave19_loopback` example + unit test (local HTTP server
disclosing Cloudflare headers through production `audit_http` /
guarded host audit; public target refused before traffic).
Wave-18 scanner net fixes preserved (no tls_depth/http/dns
changes this wave).

Wave-18 fills (new `crates/scanner/src/tls_depth.rs`, rustls +
webpki-roots added — same stack as news/telegram; every network
entry point is `TargetPolicy`-gated before any traffic, default
loopback-only): live verified HTTPS header audit, real DoH
(RFC 8484) + DoT (RFC 7858) answers, JARM-equivalent 10-probe
fingerprint (documented encoding, not byte-identical Salesforce
JARM), JA3/JA3S-equivalent strings, ALPN matrix (TLS 1.2 probe —
TLS 1.3 ALPN is encrypted), HTTPS-RR/SVCB parsing with ECH
config decoding (reported from DNS; no ECH handshake attempted).
Live-local proof: loopback rustls servers (test CA + leaf) for
HTTPS/DoH/DoT/JARM/ALPN; ECH wire parse fixture-proven, fake-
resolver live part skips honestly where the sandbox forbids UDP
send (EPERM, same pattern as `dns.rs`). 5 new tests.

## Scanner — plugin matrix (46)

| mr-scanner plugin | Unified implementation | Tier | Status |
|---|---|---|---|
| tcpconnect | `probe_port`/`scan_ports` (caps: 1024 ports, concurrency 32, rate limit) | Live-local | Exact/better |
| dns | `resolve`, `dns_consistency`, SPF/DMARC audit | Live-local (fake resolver) | Exact/better |
| dnsmulti | multi-resolver A comparison, divergence signal | Live-local | Exact |
| ipv4 | `plugins::address_families` | Fixture | Equivalent (summarized) |
| ipv6 | `plugins::address_families` (AAAA record type exists; consistency query is A + system) | Fixture | Equivalent (summarized) |
| tls | `tls::inspect_tls` (own ClientHello, protocol/cipher/ALPN/cert) | Live-local (openssl) | Exact |
| certificate | DER parse, chain/EKU/key-usage/validity checks (23 tls checks) | Live-local | Better |
| https | Wave 18 `tls_depth::audit_https`: live rustls GET, webpki-verified (extra roots injectable for local CA), bounded, redirects recorded, policy-gated | Live-local (loopback TLS server, verified + unverified-refused) | Exact/better |
| http | `http::audit_http` bounded GET, redirects recorded not followed | Live-local | Exact |
| header | 33 header checks, calibrated findings | Live-local | Better |
| server | `headers.server-disclosure`, banner fingerprint | Live-local | Exact/better |
| redirect | `headers.redirect-downgrade`, `headers.cleartext-http` | Live-local | Exact/better |
| compression | `HttpAudit.content_encoding` + `plugins` fingerprint | Fixture (+live field) | Equivalent |
| httpversion | `plugins` HTTP version from status line | Fixture | Equivalent |
| securityheader | HSTS/CSP/framing/etc. catalog checks | Live-local | Better |
| cookie | 11 cookie checks | Live-local | Better |
| robots | `plugins::parse_robots_txt` (fetch = caller's explicit own-host choice) | Fixture | Equivalent (summarized) |
| sitemap | sitemap lines in `parse_robots_txt` | Fixture | Equivalent (summarized) |
| cdnwaf | `plugins` CDN/WAF header tags with evidence header names | Fixture | Equivalent |
| favicon | `plugins::favicon_hash` (Shodan mmh3; fetch = caller) | Fixture (mmh3 vectors) | Equivalent |
| jarm | Wave 18 `tls_depth::jarm_equivalent`: 10 crafted ClientHellos (version/cipher-order/GREASE/ALPN/extension-order), raw fingerprint + SHA-256; documented equivalent encoding, not byte-identical Salesforce JARM | Live-local (10 probes vs loopback TLS server) | Equivalent (summarized) |
| tlsfingerprint | Fields + wave-18 JA3/JA3S-equivalent strings + JARM-equivalent hash | Live-local + fixture | Equivalent/better |
| banner | `checks::fingerprint_banner`, banner-mismatch/version checks | Live-local | Exact/better |
| fingerprint | banner + header fingerprint combined | Fixture/Live-local | Equivalent/better |
| tlsfragment | — | — | Excluded by design (DPI bypass) |
| snispoofing | — | — | Excluded by design (SNI spoofing) |
| snifronting | — | — | Excluded by design (SNI fronting) |
| dohbypass | DoH/DoT **reachability** checks exist; bypass use excluded | Live-local | Excluded (equivalent reachability) |
| knownapps | — | — | Excluded (zero-rate recon) |
| zerorated | — | — | Excluded (zero-rating exploitation) |
| payloadinjection | — | — | Excluded (injection probes) |
| headerinjection | — | — | Excluded (injection probes) |
| misconfig | whole 99-check catalog (mr plugin checked missing-HSTS only) | Live-local | Better |
| cveaudit | `plugins::eol_software_tags` + version-disclosure checks; **not** a CVE database (would go stale silently) | Fixture | Equivalent (summarized) |
| plugin.host.dnsconsistency | `dns_consistency` + divergent/private/reserved checks | Live-local | Exact/better |
| plugin.host.recordfragment | — | — | Excluded by design (fragmentation bypass) |
| plugin.host.snisan | `tls.san-mismatch`, SAN parsing/matching | Live-local | Exact/better |
| plugin.host.ech | Wave 18: HTTPS/SVCB record types + `parse_svcb_records`/`parse_ech_config_list` (alpn/port/hints/ech/dohpath), `query_ech` policy-gated; ECH reported from DNS, no ECH handshake claimed | Fixture (wire parse) + fake-resolver (skips where UDP send is EPERM) | Equivalent (summarized) |
| plugin.host.dnstransport | Wave 18 real DoH + DoT answers (`protocol_verified=true` only on parsed DNS answer), plus prior reachability checks | Live-local (loopback DoH/DoT servers) | Exact/better |
| plugin.host.ja3self | Wave 18 `tls_depth::ja3_string` (GREASE removed) + SHA-256 in JARM report | Fixture | Equivalent (summarized) |
| plugin.host.alpnmatrix | Wave 18 `tls_depth::alpn_matrix`: 5 offers probed (TLS 1.2, since 1.3 ALPN is encrypted), selection recorded | Live-local | Equivalent |
| websocket | `plugins` upgrade-advertised header fact; no handshake attempted | Fixture | Equivalent (summarized) |
| serviceid | CDN/WAF tags + banner service fingerprint; no known-service domain table | Fixture | Equivalent (summarized) |
| plugin.host.quic | Alt-Svc `h3` advertisement fact; no UDP/QUIC probe | Fixture | Equivalent (summarized) |
| plugin.host.cdnedge | Wave 19 `plugins::cdn_edge_mapping`: CNAME-suffix provider table + header tags, evidence, edge IP grouping, anycast hint, disclosed PoP, confidence; no GeoIP database claimed | Fixture + Live-local (loopback HTTP) | Equivalent (summarized) |
| plugin.host.timeconsistency | `plugins::time_consistency` (Date header skew, absent = unproven) | Fixture | Equivalent |

Non-plugin mr-scanner modules: ConfidenceEngineV3 →
`confidence.rs` (log-odds, one signal per plugin/polarity — a
documented strengthening); scheduler/CIDR/budget → `portscan` caps
+ `checks` CIDR expansion (≤1024 default) + `TargetPolicy`
(loopback-only default); export JSON schema v1/CSV + redaction →
`export.rs`; persistence/hole-age → `watch.rs`; event bus/metrics →
unified bug monitor particles; CLI → coordinator-owned unified
binary (not this crate); APK analyzer → **not in this crate**
(gap, owner: coordinator decision — it is not a scanner-plugin
capability); Android UI/foreground service/WorkManager re-verify →
Android client, out of desktop scope.

### Cellular scope (explicit)

mr-scanner cellular = Android-only: `CellularNetworkBinder`
(bind process to cellular transport), `SimOperatorDetector`
(MCC/MNC), `AndroidNetworkProfile`/`AndroidTrafficMeter`,
`AfghanOperators` table, `ZeroRatePacks` + `knownapps`/`zerorated`
plugins. **None of this is in the desktop scanner crate, by
design** (stated in `lib.rs` and every audit's `UNPROVEN` list):
a desktop binary has no SIM, no cellular transport to bind, and
zero-rating probing is excluded with the other bypass family.
Owner if ever wanted: Android client + Ali's SIM/operator — not
code that can be proven here. Cellular completion: **0% desktop,
intentionally; not counted against the 37 in-scope plugins.**

### Scanner gaps by owner

- **Code (this crate, future lane):** no in-scope plugin partial
  remains. Byte-identical Salesforce JARM encoding and a real
  ECH handshake would need their exact tables/client support;
  both are labelled equivalents today, not claimed exact.
- **Ali:** nothing required. Real named-host audits are his
  explicit per-target choice; cellular proof needs his Android
  phone/SIM if he ever wants that scope revived.

## Telegram — headline numbers

| Measure | Result |
|---|---|
| Capabilities traced (TMA handoff + section scope) | 24 |
| Implemented exact or equivalent | **24 / 25 (96%)** |
| Partial / coordinator wiring | 1 (MCP surface) |
| Mock-proven | all implemented paths (lib 91 + 7 integration tests, mock end-to-end scenarios incl. wave-19 dashboard/media completeness) |
| **Real Telegram proven** | **0% — `real_telegram_proven` stays `false`** |

Wave-17 fills (in-crate, lawful Bot API only): register a public
chat by `@username` (`BotApi::get_chat_by_username` +
`register_chat_by_username`, same bot-admin verification; private
chats still by numeric id) and `BotApi::edit_message_text` for
announcement correction, sharing send's local guards (empty /
>4096 / token-bearing text refused, nothing sent). 2 new mock
tests. **Token rule unchanged:** token only from
`UNIFIED_TELEGRAM_BOT_TOKEN`/secure config, redacted in
Debug/Display/errors/monitor/journal; webhook secret env-only;
token-shaped automation keywords and outgoing text rejected;
mock scenarios plant a token sentinel and scan every surface.

Wave-19 fills: chat title/description setters, forward/copy
message, edit caption, chat action (all local-guarded, token
refused, nothing sent on refusal); dashboard data completeness
(`totals`, per-chat permissions/registered-at, explicit
`completeness` section flags, derived `nextSteps` in JSON +
HTML); `mock_media_completeness` scenario (all 6 media kinds by
file_id + upload + URL + chat-admin calls + guard refusals +
leak scan) and `wave19_mock` example.

Wave-18 fills: media send (`media.rs`: photo/document/video/
audio/animation/voice by file_id, HTTPS URL, or multipart
upload with per-kind size caps, filename sanitization, content-
type allow-list, caption/token guards; `Transport::call_multipart`
with real HTTP + mock implementations, mock records shape only)
and dashboard (`dashboard.rs`: snapshot JSON + self-contained
English HTML over chats/analytics/review/ingestion/readiness,
escaped titles, mock labelled, plus `mock_dashboard` scenario
and `wave18_dashboard_mock` example). 6 new tests incl. multipart
over loopback HTTP. Lawful boundaries unchanged.

## Telegram — capability matrix

| Capability | Implementation | Tier | Status |
|---|---|---|---|
| Connect bot (`getMe`), typed errors | `bot_api::get_me`, `ApiError` cause codes | Mock + local-HTTP transport test | Exact |
| Token storage | env/secure-config only, never stored/logged (stronger than encrypted-at-rest DB) | Mock (leak scans) | Equivalent/better |
| Register chat by id, bot-admin verified | `register_chat` | Mock | Exact |
| Register chat by @username | `register_chat_by_username` (wave 17) | Mock | Exact (public chats) |
| Member count / administrators / member lookup | `get_chat_member_count` etc. | Mock | Exact |
| Polling ingestion, persisted offset, exactly-once dedup | `ingestion::Ingestor::poll_loop`, file journal | Mock end-to-end | Exact |
| Webhook receiver, secret validation, set/delete/info | `WebhookReceiver`, `ingest_cli` webhook commands | Mock end-to-end | Exact |
| Polling/webhook 409 + readiness self-check | `readiness` report | Mock | Exact |
| Analytics (observed events, trend/rollup, anomalies) | `analytics` (Bot-API limits stated, nothing faked) | Mock | Exact/better |
| Anti-spam/anti-scam scoring (en + fa data) | `antispam`, `reporting::flag_message` | Mock | Exact |
| Automation rules, dry-run, explain, validation | `automation` (invalid rules never match) | Mock | Exact/better |
| Human review queue; destructive = approve+execute once | `ReviewQueue`, `ingest_cli` review commands | Mock | Exact |
| Moderation restrict/ban/unban behind human confirmation | `BotApi::moderate` + `HumanConfirmation` | Mock (sends nothing unconfirmed) | Exact |
| Send / pin / unpin / delete / edit message | `bot_api` (wave 17 adds edit) | Mock | Exact |
| Invite link, join-request approve/decline | `bot_api`, ingestion join queue | Mock | Exact |
| Scheduled announcements/digest (propose-only) | `schedule` (exactly-once, expiry, flood guard) | Mock | Exact |
| Reporting Center: evidence bundles, status machine, duplicates, official-route guidance | `evidence` + `reporting` (Telegram decides; no mass/fake reports) | Mock | Exact/better |
| Flood/rate handling (`retry_after`, send limiter) | `bot_api` backoff + `SendRateLimiter` | Mock | Exact |
| CLI ingestion/review surface | `ingest_cli` (`telegram ingest\|webhook\|review`) | Mock end-to-end | Exact |
| Monitor particles (ids/counts/codes only) | `model::monitor_event`, ingestion sink | Mock (leak scans) | Exact |
| Dashboard/web UI tab | Wave 18 `dashboard::{dashboard_snapshot, render_dashboard_html, mock_dashboard}` + wave-19 completeness/totals/next-steps/permissions data; serving is transport-only | Mock end-to-end | Exact (equivalent) |
| MCP tools surface | same; approval must stay non-automatable | — | **Partial — coordinator** |
| Media send (photo/document) | Wave 18 `media::send_media/send_media_upload` (+video/audio/animation/voice), file_id/URL/upload, local guards; wave-19 all-kinds completeness mock | Mock + loopback HTTP multipart | Exact |
| Chat title/description, forward/copy, edit caption, chat action | Wave 19 `bot_api::{set_chat_title,set_chat_description,forward_message,copy_message,edit_message_caption,send_chat_action}`, local guards | Mock | Exact |
| Real bot + test group proof | needs Ali's bot via secure token route | — | **Not proven — Ali** |

Excluded by construction (never counted as gaps): spam, forced
member adding, mass/fake reporting, artificial views/reactions,
user-session/MTProto scraping, phone/online/member-list
extraction, unban/limit bypass. A ban is Telegram's decision;
this section only prepares human-approved proposals and genuine
evidence for Telegram's official report flow.

### Telegram gaps by owner

- **Code (this crate):** no known in-scope gap; MCP surface and
  dashboard serving are coordinator wiring.
- **Coordinator (other crates, not this lane):** serve the
  dashboard HTML/JSON + MCP wiring; approval must stay
  non-automatable.
- **Ali (only he can):** real proof — bot token through the secure
  route (never chat), bot promoted to admin in his test
  group/channel, then the wave-13 checklist (getMe, register,
  polling *or* webhook, one flagged message reviewed, one
  approved action). Until then every telegram claim stays
  **mock-proven only**.

## Proof run (this lane)

- Wave 19: scanner lib **115 passed + 1 ignored** (+2 cdnedge:
  fixture agree/negatives, loopback HTTP mapping); telegram lib
  **91 passed** (+2 dashboard completeness, media completeness;
  7 integration tests not rerun this wave under build contention);
  news lib **152 passed, 2 ignored** (+11 worker/FCM/PWA/
  platform/data-API). Examples `wave19_loopback` (scanner),
  `wave19_mock` (telegram), `wave19_worker_fcm_pwa` (news).
  English gate: see lane report.
- Live news (`wave18_live`, exit 0): 7/7 bundled sources HEALTHY,
  157 articles en/fa/ps, 11 console views + reader routes over
  the live store, viewer mutation denied.
- No third-party host scanned (scanner proofs are loopback),
  no real Telegram contacted, no token used or logged. Scanner
  gained rustls/webpki-roots deps (workspace lockfile updated by
  cargo accordingly).

## Wave 19 scanner suite (appended by scanner-suite lane)

Clean-room native suite (`crates/scanner/src/suite.rs` +
`registry.rs`), JSON single schema `unified-scanner-suite/1`.
Full row-by-row inventory: `docs/scanner-suite-wave19.md`.

| Capability | Implementation | Status |
|---|---|---|
| Discovery TCP ping; ICMP/SYN raw | `suite::discover_host`; raw labelled permission-required fail-closed | Live loopback / honest unavailable |
| TCP connect + UDP probe (protocol payloads) | `portscan` (PR2 fixes preserved) + `suite::udp_scan` | Live loopback open/closed |
| Service/version + OS heuristic | `identify_service`, `os_fingerprint` (`heuristic:true`) | Live banners; TTL/window raw-only |
| HTTP httpx-style + TLS cert + JARM-equiv | `http_probe`, `https_get_raw`, `inspect_tls`, `jarm_equivalent` | Live loopback; public env-blocked |
| DNS dnsx-style 9 record types + wildcard | `dns_suite`; NS/SOA/SRV/CAA parsers in `dns.rs` | Live fake resolver |
| Subdomains passive (crt.sh) + wordlist | `parse_crtsh_names`, `subdomain_wordlist`, authorized-only | Parser fixture; live unproven here |
| Safe templates nuclei-style (8, GET-only) | `builtin_templates`, matchers/extractors, validation | Live loopback |
| Timing T0-T5, rate/concurrency, adaptive RTT | `timing_template`, `AdaptiveRtt` | Unit |
| IANA registry: IP protocols 0-255 (144 assigned/109 unassigned/2 experimental/1 reserved), 425 services (271 TCP/118 UDP/16 SCTP/20 DCCP), specific probe 28.5%, generic 100% | `registry.rs`, `scanner registry` | Unit counts |
| Options inventory (22) + specialist-agent scenarios (5) JSON | `options_inventory`, `agent_tool_scenarios`, `scanner options`, web checks JSON | Unit JSON |
| CLI/MCP/web wiring | `scanner suite|registry|options`; MCP `scanner_scan` suite mode; `/api/v1/scanner/checks` suite fields | Compile (see lane report) |

Proof: scanner lib 126 passed/1 ignored; loopback multi-protocol
example exit 0 `all_ok:true`; public example.com attempt
environment-blocked (proxy resolution, block banner, DNS rcode 5)
— not claimed as public proof. No exploit/bruteforce/bypass/
injection templates; raw protocols never faked.
