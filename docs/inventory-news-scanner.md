# Inventory — AfghanistanNews + MrScanner → Ali Studio (wave 18b)

Every route, tool, feature and Android surface of the two original
repos, mapped to the unified Rust tool. Inventory only — no code
changed by this document. Detail/proof per row lives in
`docs/traceability-news.md` (72 rows) and
`docs/traceability-scanner-telegram.md` (46 plugins); this file is
the complete surface map + the per-repo deletion checklist.

Sources read 2026-12-23:
`~/workspace/projects/repo-unification-review/afghanistan-news`
(195 files: Go backend, `admin/`, `app/`, `android/`, contracts,
scripts, workflows) and `…/mr-scanner` (169 files: Kotlin
`core`/`cli`/`app`, `dist/` APKs, tools, workflows).
Target: `crates/news`, `crates/scanner`, wiring in
`crates/unified` (CLI, `/api/v1/*`, `/admin/*`, MCP tools),
skills in `crates/skills`.

**Status:** ✅ exact or summarized better/stronger equivalent
(Ali's wave-17 completion rule) · ◐ partial (owner named) ·
✕ missing · ⛔ excluded by design (never counted as a gap).
Product strings English-only; fa/ps is content data.

## Headline

| Repo | Surfaces inventoried | ✅ | ◐ | ✕ | ⛔ |
|---|---|---:|---:|---:|---:|
| afghanistan-news | 47 HTTP routes, 4 binaries, 15 scripts, 26 Makefile targets, 2 web UIs, 16 Android routes, 2 workflows | most (traceability 63/72 rows) | HTTP mutation transport, FCM delivery, worker loop, env surface | native APK, legacy-DB migration, backup drill, currency/fuel provider | — |
| mr-scanner | 46 plugins, 20 CLI commands, 5 Android tabs, APK analyzer, cellular stack, 2 workflows, 24 dist artifacts | 36/46 plugins (36/37 in-scope) | cdnedge, CLI-history surface | APK analyzer in unified, native Android app | 9 bypass/injection/zero-rate plugins + cellular |

**Neither repo is deletable today** — see checklists at the end.
The blockers are transport/Android/credentials, not core logic.

---

## A. afghanistan-news

### A1. Public HTTP routes (Go `server.go:103-125`, OpenAPI contract)

Unified handlers are pure functions in `crates/news/src/api.rs`;
HTTP wiring in `crates/unified/src/wave11_api.rs` is read-only
behind the admin-token gate under `/api/v1/news/*` (the gateway
owns `/v1/*`, so there is no public unauthenticated `/v1/news/*`).

| # | Original route | Unified | Status |
|---|---|---|---|
| 1 | `GET /v1/home` | `api::home/home_with_topics` → `GET /api/v1/news/home` | ✅ |
| 2 | `GET /v1/articles` (cursor, filters, sort) | `api::list_articles` → `/api/v1/news/articles` (+ `/headlines`) | ✅ better (more filters) |
| 3 | `GET /v1/articles/{id}` | `api::get_article` → `/api/v1/news/articles/{id}` | ✅ |
| 4 | `GET /v1/articles/{id}/related` | `api::related_articles` → `…/{id}/related` | ✅ |
| 5 | `GET /v1/categories` | `api::categories` (30) → `/api/v1/news/categories` | ✅ |
| 6 | `GET /v1/provinces` | `api::provinces` (34) → `/api/v1/news/provinces` | ✅ |
| 7 | `GET /v1/provinces/{id}/articles` | `api::province_articles` → wired | ✅ |
| 8 | `GET /v1/sources` | `admin::sources_registry`/`api::sources` → wired | ✅ better-equivalent |
| 9 | `GET /v1/sources/{id}` | `api::source_by_id` → wired | ✅ |
| 10 | `GET /v1/search` | `api::search_articles(_ranked)` (operators, fa/ps folding, facets) → `/api/v1/news/search` | ✅ better |
| 11 | `GET /v1/clusters/{id}` | `api::cluster_articles` → wired (+ editorial merge/split beyond Go) | ✅ better |
| 12 | `GET /v1/feed-pack/version` | `api::feed_pack_version` + `ImportHistory::latest_committed_version`; **no HTTP route wired** | ◐ handler ✅, transport owner `crates/unified` |
| 13 | `GET /v1/config` | `api::server_config`; **no HTTP route wired** | ◐ transport |
| 14 | `POST /v1/push/register` | `api::PushRegistry` (token hashed, idempotent); **no HTTP route wired** | ◐ transport |
| 15 | `DELETE /v1/push/registrations/{id}` | `PushRegistry` unregister; **no HTTP route wired** | ◐ transport |
| 16 | `GET /v1/notifications` | `api::notifications` → wired | ✅ |
| 17 | `GET /v1/rss.xml` | `api::rss_xml`; **no HTTP route wired** | ◐ transport |
| 18 | `GET /v1/trending` | `api::trending` → wired | ✅ better |
| 19 | `GET /health/live` | `admin::liveness` shape; route = unified `/admin/health` family | ✅ equivalent |
| 20 | `GET /health/ready` | `admin::readiness` shape | ✅ equivalent |
| 21 | `GET /metrics` (Prometheus) | `admin::prometheus_metrics`; unified `/metrics` exists | ✅ |

Cross-cutting: ETag/304 (`api::etag_for`), error envelope
(`ApiError::envelope`) ✅; per-route rate limiting (search/push
buckets in Go middleware) = transport owner ◐; CORS origins env
◐ (unified config).

### A2. Admin HTTP routes (Go `server.go:128-149`, all `requireAuth` except login/logout)

Logic in `crates/news/src/admin.rs` + `console.rs`
(`ConsoleState::view/mutate`, role-checked + audited). Read views
wired: `GET /api/v1/news/dashboard|reference|feeds|activation`.
**No admin mutation is HTTP-wired yet** — that is the single
biggest transport gap.

| # | Original route | Unified | Status |
|---|---|---|---|
| 1 | `POST /admin/api/login` | `console::AdminUserStore::authenticate` (no-oracle, salted iterated hash) + `admin::issue_session` (same `b64url(claims).b64url(HMAC-SHA256)` wire format) | ◐ logic ✅, HTTP+cookie transport missing |
| 2 | `POST /admin/api/logout` | session expiry model in `admin.rs` | ◐ transport |
| 3 | `GET /admin/api/me` | `admin::me` + role matrix `admin::can` (SUPER_ADMIN/EDITOR/SOURCE_MANAGER/VIEWER) | ◐ transport |
| 4 | `GET /admin/api/dashboard` | `admin::dashboard` → wired `/api/v1/news/dashboard` | ✅ |
| 5 | `GET /admin/api/feeds` | `admin::list_feeds` → wired `/api/v1/news/feeds` | ✅ |
| 6 | `POST /admin/api/feeds` | `admin::create_feed` (SSRF-checked, dup 409) via console mutation | ◐ transport |
| 7 | `GET /admin/api/feeds/{id}` | `admin::feed_detail` | ◐ transport |
| 8 | `PATCH /admin/api/feeds/{id}` | `admin::update_feed` (+ `remove_feed`, beyond Go) | ◐ transport |
| 9 | `POST /admin/api/feeds/{id}/test` | `pipeline::ingest_url` into scratch DB + health retry explanation | ◐ transport |
| 10 | `GET /admin/api/feeds/{id}/history` | `api::feed_health(_detail)` summarized counters (not event rows) | ✅ equivalent, ◐ transport |
| 11 | `POST /admin/api/feedpacks/import` (dry-run/commit) | `api::opml_import` + `admin::ImportHistory` | ◐ transport |
| 12 | `GET /admin/api/feedpacks` | `ImportHistory::list` (console `imports` view) | ◐ transport |
| 13 | `GET /admin/api/articles` | editorial list/review queue in `api.rs` (console `articles` view) | ◐ transport |
| 14 | `GET /admin/api/articles/{id}` | `api::get_article_editorial` | ◐ transport |
| 15 | `PATCH /admin/api/articles/{id}` | `api::update_article` (+ create/delete/bulk review/scheduled publish/optimistic concurrency/edit audit — beyond Go) | ✅ better, ◐ transport |
| 16 | `POST /admin/api/push/preview` | `admin::PushLedger::preview` (console `push.preview`) | ◐ transport |
| 17 | `POST /admin/api/push/send` | `PushLedger::send` — honest `DRY_RUN` w/o FCM credentials, dedup 409, throttle 429 (6/h, 40/d) | ◐ transport + FCM credentials (Ali) |
| 18 | `GET /admin/api/push/events` | `PushLedger::list` (console `push` view) | ◐ transport |
| 19 | `GET /admin/api/audit` | `admin::AuditLog` (console `audit` view, denials+failures audited) | ◐ transport |
| 20 | `GET /admin/api/reference` | `admin::reference` → wired `/api/v1/news/reference` | ✅ |
| 21 | `GET /admin/api/activation` | `admin::activation_waves` → wired `/api/v1/news/activation` | ✅ |
| 22 | `POST /admin/api/activation` | `admin::activation_plan` (waves 1–4, Go priority/source-type semantics); enabled-flag persistence = store owner | ◐ transport+persistence |

Beyond Go: admin user management (`AdminUserStore`
seed/upsert/disable, last-super-admin lockout guard) ✅ logic.

### A3. Static / web UI routes (Go `server.go:152-156`)

| Original | Unified | Status |
|---|---|---|
| `GET /` landing/service index | unified dashboard/API index | ✅ equivalent |
| `GET /admin/` + `/admin` redirect — editorial console (`admin/index.html+app.js+styles.css`: dashboard/feeds/articles/imports/push/waves/audit/reference) | `console::render_console_html` — all **11 views** (adds users/health/metrics), English, `data-action` mutations | ◐ pages ✅, HTTP serving+auth transport = `crates/unified` |
| `GET /app/` + `/app` redirect — web reader preview (`app/index.html+app.js+app.css`) | `console::render_reader_html` (see A6) + PWA manifest/service worker | ◐ pages ✅, serving = unified |
| Static traversal guard | route parsing refuses traversal in-crate | ✅ |

### A4. Ingestion / worker features (Go `internal/{ingest,feed,push,store,model}`)

All ✅ (traceability §1, 14/14): OPML 2.0 parse (676 feeds/37
folders, caps+canonical dedup — better), import reconcile
dry-run/commit, poll tiers BREAKING 3m/HIGH 5m/NORMAL 12m/SLOW
30m/OPPORTUNITY 60m + backoff/jitter, SSRF-guarded conditional
GET (ETag/IMS, redirect re-check, quarantine — stricter ranges),
per-domain concurrency + circuit breaker + rate limiter,
RSS2/RDF/Atom parsers (+JSON Feed/sitemap/Google-News sitemap
beyond Go), HTML sanitizer/normalizer, feed autodiscovery
(beyond Go), dedup GUID→canonical URL→content hash→title≤48h,
cross-language simhash clustering (labelled 49 items F1 1.000),
classifier (category + 34 provinces) + opportunity extraction
(jobs/tenders), deterministic breaking rule, push enqueue
dedup/throttle/topic routing (decision+ledger; FCM send ◐),
feed health states/score/stale-empty, full-text extraction
enrichment (beyond Go), particle bug monitor (beyond Go).
Bundled pack: 7 vetted sources live-proven HEALTHY 7/7
(wave18_live, 157 articles en/fa/ps); full 676-feed pack imports
via OPML ✅. Worker *loop* (separate process/scheduler tick) ◐
owner `crates/unified`; leases summarized single-process ✅.

### A5. Binaries, scripts, build/deploy tools

| Original tool | Unified | Status |
|---|---|---|
| `backend/cmd/api` (API + optional embedded worker) | unified binary + `/api/v1/news/*` + `POST /admin/news/fetch`, `GET /admin/news` | ◐ mutation routes + worker loop (A2/A4) |
| `backend/cmd/worker` (standalone ingestion) | pipeline in-crate; scheduler loop not wired | ◐ `crates/unified` |
| `backend/cmd/seed-fixtures` | OPML import + bundled pack + JSONL store seeding | ✅ equivalent |
| `backend/cmd/migrate-data` (SQLite→Postgres) | not ported; no legacy DB exists in unified | ✕ (only if a real legacy DB appears) |
| PostgreSQL 17 + SQLite dialect parity, migrations `0001_init.sql` ×2, sequence resync | single-file JSONL `store::NewsDb` (torn-line recovery, compact) | ✅ equivalent for unified scope; multi-process Postgres scale-out ✕ by design |
| `docker-compose.yml`, `backend/Dockerfile` | single unified binary packaging | ✅ equivalent (no compose needed) |
| `.env.example` config surface (~30 keys: addr, DB, worker, fetch, rate limit, CORS, admin session/seed, FCM, push caps, static dirs) | `news_feeds` config + push-cap constants only | ◐ full env surface = unified config owner |
| Makefile 26 targets (preview/backend/worker/smoke/bootstrap/acceptance/seed/pg/migrate/parity/backup/restore/stack/android/verify…) | unified CLI + cargo tests + live examples | ◐ equivalents exist per-function; no 1:1 make surface (summarized) |
| `scripts/` 15 shell scripts (acceptance 48 checks, backup/restore, bootstrap, import_feedpack, migrate_to_postgres, pg_status, preview, resign-apk, run_production_stack, seed-and-verify, seed_demo_push, smoke, start_worker) | acceptance→Rust tests (141 unit+2 cluster+1 live-api, 2 ignored) + wave14–18 live examples ✅ better; backup→JSONL copy+compact ◐ no scripted drill ✕; resign-apk ✕ (no APK); rest summarized ✅ | mixed, see left |
| `.github/workflows/ci.yml` (Go tests SQLite+Postgres, seed, acceptance, OPML identity gate, Android API-21 gate, APK build) | unified CI (exact-head) + english-gate | ◐ Android/APK jobs have no unified counterpart |
| `.github/workflows/release-apk.yml` (keystore restore, signed APK) | — | ✕ no APK release path |
| `contracts/openapi.yaml` + `contracts/admin-api.md` | shapes asserted in Rust contract tests; docs not carried over | ✅ equivalent (contract), ✕ as published contract files |
| `feedpacks/…-v0.3.opml` ×3 copies (root, backend resources, Android assets; 676 feeds) | importable via `news opml-import`; bundled 7-source pack in-crate | ◐ **full 676 pack is data — must be preserved before deletion** (checklist) |
| Test fixtures `backend/testdata/feeds/*` (9: atom/rdf/rss2/cdata/duplicate-guid/huge/malformed/missing-date/mixed-script) | Rust parser tests + cluster corpus | ✅ equivalent coverage |

### A6. Android reader (`android/`, Kotlin/Compose/Room/Hilt/WorkManager/FCM)

App: `com.afghanistan.news`, versionName 1.3.0 (code 4),
minSdk 21 / target+compile 36, ABIs armeabi-v7a+arm64-v8a+x86+
x86_64, R8 minify, release signing via keystore.properties/env.
Unified equivalent = **Android-equivalent web reader**
(`console.rs`, summarized per completion rule) — feature-
equivalent, **not a native APK**.

| Android surface | Unified | Status |
|---|---|---|
| Routes (16): home, afghanistan, world, categories, saved, more, search, notifications, article/{id}, category/{id}, province/{id}, source/{id}, provinces, sources, settings, about (+ onboarding) | `ReaderRoute` parse+render: home/afghanistan/world/categories/category/more/article/province/provinces/sources/saved/notifications/settings/about/onboarding/search | ✅ equivalent |
| Bottom navigation (Home/Afghanistan/World/Categories/More) | reader nav | ✅ equivalent |
| Onboarding (bundled OPML 676/37, language, optional server URL) | `reader_onboarding` + route | ✅ equivalent |
| Article reader (Custom Tabs original, share, reader scale, data-saver) | article route: full text, original+share links, text scale, data-saver image suppression, related | ✅ equivalent |
| Saved/bookmarks + offline (Room: articles/sources/categories/provinces/article_categories/article_provinces/bookmarks/offline_items/notification_items/sync_metadata/push_topics = 11 entities + DAOs) | `ReaderState` saved/offline/read ids, JSON persistence, cache-budget prune (bookmarks survive), service-worker cache | ✅ equivalent |
| Search UI + recents (max 8) | search route + deduped capped recents over §A1.10 | ✅ equivalent |
| Provinces/Sources directories | reader routes | ✅ equivalent |
| Notifications inbox | notifications route + seen watermark | ✅ equivalent |
| Settings (DataStore: language fa/ps/en, theme, followed province, push toggles, cache budget 120 MB, data-saver, text/reader scale, recents, server URL test/save) | `ReaderSettings` validation (https; http loopback only) + settings route; UI English, language selects content | ✅ equivalent (fa/ps UI strings intentionally not ported — owner rule) |
| Retrofit `NewsApi` (16 endpoints = A1 minus rss/trending) | same handlers (A1) | ✅/◐ per A1 transport |
| Push: FCM `AfNewsMessagingService`, topic catalog (breaking/province/jobs), token sync | registry/topics/FCM message shape ✅; **FCM delivery + Android service ✕** | ◐ owner Android + FCM credentials (Ali) |
| WorkManager: Refresh 30m, PushSync 24h, CacheCleanup 12h | `ReaderState::sync_plan` same intervals/due flags; execution = browser/OS | ✅ equivalent |
| Deep links: verified App Links `https://afghanistan.news/a/…` + `/province/…`, `afnews://` scheme, push intent, launcher shortcuts (search/saved) | `app://article/{id}` emitted in push preview/send + parsed server-side; Android intent handling ✕; domain verification files not in unified | ◐ |
| Permissions: INTERNET, ACCESS_NETWORK_STATE, POST_NOTIFICATIONS, RECEIVE_BOOT_COMPLETED (WAKE_LOCK removed) | n/a web reader | ✅ equivalent |
| Backup/data-extraction rules, network security config, splash/launcher icons, fa/ps/en strings | PWA manifest/service worker; icons/strings not ported | ◐ summarized |
| Platform compat layer (API 21 gates: `PlatformCompat`, `check_deps_api21.py`, `check_sources.py`) | n/a | ✅ obsolete in equivalent |
| Unit tests (RelativeTime, ServerUrl, ArticleMapping, RefreshPolicy) | Rust reader/settings tests | ✅ equivalent |
| **APK build/signing/distribution** | — | ✕ owner Android lane/release |

### A7. Unified-only news tools (no original counterpart)

CLI `unified news parse|search|fetch|feeds|bundled|classify|
opml-import|opml-export` (+ legacy `news-fetch`), MCP tools
`news_parse`, `news_fetch`, `news_classify`, skills
`news.parse`, `news.fetch`, `news.headline-score`,
`news.dedupe-headlines`, `news.cluster-headlines`,
`news.source-diversity` — all ✅ live in unified.

---

## B. mr-scanner (Mr Scanner Omega)

### B1. Plugins (46 in `AllPlugins.kt`; README "41" is stale)

Unified: `crates/scanner` (99-check catalog: headers 33, tls 23,
dns 19, cookies 11, ports 9, watch 4; 96/99 live-proven wave 16;
112 lib tests + 1 ignored). Every network entry point is
`TargetPolicy`-gated, default loopback-only — stricter than the
original. Full per-plugin proof: traceability-scanner-telegram.

✅ exact/better/equivalent (36): tcpconnect, dns, dnsmulti,
ipv4, ipv6, tls, certificate, https (verified rustls audit),
http, header, server, redirect, compression, httpversion,
securityheader, cookie, robots, sitemap, cdnwaf, favicon
(Shodan mmh3), jarm (10-probe equivalent encoding, not
byte-identical Salesforce JARM), tlsfingerprint (+JA3/JA3S
strings), banner, fingerprint, misconfig (whole catalog, better),
cveaudit (EOL tags summarized, not a CVE DB), dnsconsistency,
snisan, ech (SVCB/ECH-config parse from DNS, no ECH handshake),
dnstransport (real DoH+DoT answers), ja3self, alpnmatrix,
websocket (advertised fact), serviceid (tags, no domain table),
quic (Alt-Svc h3 fact, no UDP probe), timeconsistency.
◐ partial (1): **cdnedge** (DNS union + CDN tags, no edge-IP
mapping — last in-scope gap, code lane).
⛔ excluded by design (9): tlsfragment, recordfragment
(fragmentation/DPI bypass), snispoofing, snifronting,
dohbypass (reachability checks exist; bypass use excluded),
knownapps, zerorated (zero-rating exploitation),
payloadinjection, headerinjection.

### B2. CLI commands (20, `core/cli/commands/Commands.kt`; REPL `cli/Main.kt`)

Unified CLI: `unified scanner scan|audit|catalog|checks|resolve`
(+ legacy `scan`), MCP `scanner_scan`, `scanner_catalog`,
skills `scanner.scan`, `scanner.cidr`, `scanner.port-service`,
`scanner.subnet-split`; HTTP `GET /api/v1/scanner/checks`,
`GET /api/v1/scanner/last-report`, `POST /admin/scan`,
`GET /admin/scan/history` (returns empty — no history store yet).

| Original command | Unified | Status |
|---|---|---|
| `help` (`?`) | `scanner --help` | ✅ |
| `fullscan <host\|file> [--confidence] [--resume] [--profile]` | `scanner audit` (catalog+confidence) | ◐ no resume/profile/file-batch surface |
| `hostscan <host\|file>` | `scanner scan`/`audit` | ◐ no file-batch |
| `fragment <host>` | — | ⛔ bypass |
| `sni --target [--candidates]` | SAN checks only | ⛔ fronting/spoofing excluded |
| `selftest` | catalog validation + test suite | ✅ equivalent |
| `set <key>=<value>` / `get [key]` (ConsoleSettings, ~30 keys: concurrency, timeouts, retries, thresholds, dns region/servers, ports, fragment/ECH/QUIC/CDN/ALPN/DoT/JA3 toggles, splits, budget profile, checkpoint cadence, export schema, redaction, update check, operator hint, zero-rate canary…) | unified config + CLI flags (`--ports/--no-dns/--no-tls/--no-http/--timeout-ms`) | ◐ summarized; bypass/zero-rate keys ⛔ |
| `dnsrank [operator]` | DNS consistency + SPF/DMARC audit; no per-operator ranking store | ◐ |
| `export <scan-id> [--out] [--format=json\|csv]` | `export.rs` JSON schema v1/CSV + redaction | ✅ logic, ◐ no CLI verb/history store |
| `history` | `GET /admin/scan/history` = empty; last-report only | ◐ |
| `holes [--open\|--closed]` (hole-age) | `watch.rs` persistence/hole-age | ✅ logic, ◐ no CLI verb |
| `checkpoint list\|clear <id>` | caps + TargetPolicy; no checkpoint store | ◐/✕ resume surface |
| `plugins` (catalog) | `scanner catalog|checks`, MCP `scanner_catalog`, `/api/v1/scanner/checks` | ✅ better (99 checks) |
| `reverify <scan-id>` | re-run audit manually; Android WorkManager re-verify ✕ | ◐ |
| `diff <scanA> <scanB>` | — | ✕ (needs history store) |
| `metrics` | bug-monitor particles + `/metrics` | ✅ equivalent |
| `cidr <range\|file>… [--resume] [--ports]` (any size /0–/32 streamed, no cap) | CIDR expansion ≤1024 default + portscan caps (1024 ports, concurrency 32, rate limit) | ◐ deliberately capped (safety); unbounded streaming ✕ by design |
| `apk <path>` | — | ✕ **APK analyzer not in unified** (B4) |
| `update [--repo]` (GitHub Releases check) | unified update path (product-level) | ✅ equivalent |

### B3. Core engine features (non-plugin)

| Original | Unified | Status |
|---|---|---|
| ConfidenceEngineV3 (verdict scoring) | `confidence.rs` log-odds, one signal/plugin/polarity | ✅ better (documented strengthening) |
| ScanEngine + PluginDagExecutor + BudgetGuard + CidrRangeEngine + AliasPrefixDeduper | `portscan` caps + `checks` CIDR + `TargetPolicy` loopback-default | ✅ equivalent (safer defaults) |
| DnsSupport/MultiResolver, DoTClient, DnsPerformanceStore | `dns.rs` multi-resolver, consistency, SPF/DMARC; real DoH/DoT in `tls_depth.rs` | ✅ |
| TlsProbe, JarmProbe, FaviconHasher | `tls.rs` own ClientHello + DER chain checks; `tls_depth.rs` JARM-equiv/JA3/ALPN; mmh3 favicon | ✅ equivalent |
| FragmentingSocket | — | ⛔ bypass transport |
| SharedOkHttpFactory, TrafficMeter | rustls stack; monitor counters | ✅ equivalent |
| RoomLikeDatabase + InMemoryStores (scan history, holes, checkpoints) | `watch.rs` + last-report file; no full history DB | ◐ |
| EventBus, LocalMetricsStore | unified bug monitor particles | ✅ better |
| ResultJsonCodec (schema v1, `docs/schemas/result-v1.schema.json`) + ResultCsvCodec + ExportRedactor | `export.rs` + redaction | ✅ |
| UpdateChecker | product update path | ✅ equivalent |
| AfghanOperators table, ZeroRatePacks | — | ⛔ zero-rating scope |
| Tests (11 core test files: apk, db guard, favicon, jarm, confidence, dns perf, DoT, fragment, known-domains, SNI, DAG) | 112 scanner lib tests | ✅ better (fragment/SNI/zero-rate tests ⛔) |

### B4. APK static analyzer (`core/apkanalyzer/`, 4 files)

`ApkStaticAnalyzer` + `AxmlParser` (binary manifest) +
`DexHeaderReader` + `SignatureInspector`: package/version/SDK,
permissions, components+exported-without-permission, debuggable,
allowBackup, cleartext, network-security-config, DEX counts,
v1/v2/v3 signature + cert subject/self-signed/expired/SHA-256,
ABIs, strings-of-interest, findings (embedded private key,
runtime-exec, custom TrustManager, WebView JS, SMS/mic/location
permissions, unsigned, low minSdk…). **Status: ✕ not in unified
at all** (traceability: "gap, owner: coordinator decision — not a
scanner-plugin capability"). This is mr-scanner's largest
non-excluded missing feature. Android APK tab + CLI `apk` both
depend on it.

### B5. Android app (`app/`, Views/XML, single activity)

App: `com.mrscanner.omega`, versionName 2.5.0-fingerprint
(code 250), minSdk 26 / target+compile 34, ABIs armeabi-v7a+
arm64-v8a (splits+universal), release signing config in Gradle.
Unified equivalent: desktop scanner section only — **no Android
app**.

| Android surface | Unified | Status |
|---|---|---|
| Tab Home (status/creator social links: telegram/instagram/facebook/youtube/tiktok/email/channel) | dashboard section | ◐ summarized; creator links not carried |
| Tab Scan → Host sub-tab (host scan, verdict chips candidate/weak/not-vuln) | `scanner scan|audit` + checks API | ✅ equivalent (desktop) |
| Tab Scan → CIDR sub-tab (range/file picker) | capped CIDR (B2) | ◐ |
| Scan settings dialog (concurrency slider to 4096 + settings) | CLI flags/config, capped concurrency 32 | ◐ deliberately capped |
| History dialog + share JSON/CSV artifact (FileProvider) | last-report + export logic; no history/share UI | ◐ |
| Tab APK (file picker → analyzer report) | — | ✕ (B4) |
| Tab Terminal (full CLI REPL in-app) | unified CLI | ✅ equivalent (desktop) |
| Tab About (version, links, specs) | dashboard/docs | ◐ summarized |
| `ScanForegroundService` (dataSync FGS + notification) | desktop process | ✅ obsolete in equivalent |
| WorkManager `ReverifyScheduler/Worker` | — | ✕/◐ (B2 reverify) |
| Permissions: INTERNET, ACCESS_NETWORK_STATE, ACCESS_WIFI_STATE, FOREGROUND_SERVICE(+DATA_SYNC), POST_NOTIFICATIONS | n/a desktop | ✅ equivalent |
| **Cellular stack**: `CellularNetworkBinder` (bind to cellular transport), `SimOperatorDetector` (MCC/MNC), `AndroidNetworkProfile`, `AndroidTrafficMeter`, operator/zero-rate data | — | ⛔ 0% desktop intentionally; needs Ali's phone/SIM if ever revived |
| Launcher/brand icons, layouts (13), themes/colors/strings | unified frontend | ◐ summarized |

### B6. Release / repo tooling

| Original | Unified | Status |
|---|---|---|
| `dist/` 24 artifacts: APKs v2.0.0–v2.3.0-final (×4 ABI variants each, several byte-identical sizes), source tar/zip ×4 versions, `mrscanner-2.0.0-omega.zip` (18.9 MB), SHA256SUMS ×4, SPECS.md | unified release packaging | ◐ historical artifacts — preserve or accept loss (checklist) |
| `debug.keystore` committed in repo | — | ⚠ secret-adjacent: rotate/never reuse; do not migrate |
| `.github/workflows/ci.yml`, `release.yml` | unified CI/release | ◐ Android jobs no counterpart |
| `tools/difftest/compare.py`, `tools/test_creator_links.py`, `tools/verify_launch_safe.py`, `mrscanner` launcher script | catalog validation + tests | ◐ summarized |
| `docs/omega-master.md` (71 KB), CHANGELOG, crash-fix/release notes, LIMITS | traceability + this inventory | ◐ knowledge summarized, not verbatim |

---

## C. Deletion checklist — afghanistan-news

Do **not** delete until every box is checked or Ali explicitly
accepts the loss. Core logic is done; blockers are transport,
Android, credentials and data preservation.

- [ ] **HTTP mutation transport wired** in `crates/unified`:
      admin login/logout/me + session cookie, feed create/patch/
      test, OPML import, article patch, push preview/send/events,
      audit, activation POST (A2 rows 1–3, 6–19, 22).
- [ ] **Public transport completed**: `/v1/rss.xml`, `/v1/config`,
      `/v1/feed-pack/version`, push register/unregister wired
      (under whatever namespace Ali approves) + rate-limit/CORS
      policy decided (A1 rows 12–15, 17).
- [ ] **Console/reader serving**: `/admin/` + `/app/` equivalents
      served with auth; traversal guard proven live (A3).
- [ ] **Worker loop** running in unified (poll tiers, breaking
      push enqueue) with live proof over the real pack, not only
      the 7 bundled sources (A4).
- [ ] **676-feed OPML pack v0.3 preserved** inside unified (or
      archived with checksum) — it is data, not code; deleting
      the repo deletes the only copies (×3 identical).
- [ ] **Android decision made by Ali**: native APK rebuilt
      (build/signing, API 21–36, 4 ABIs) **or** web-reader
      equivalent accepted as final. Until then repo is the only
      APK source.
- [ ] **FCM**: credentials provisioned via secure route + real
      push delivered to a real device, or push formally dropped.
      (Never a token/credential in chat or repo.)
- [ ] **Domain/App Links**: `afghanistan.news` ownership,
      `/.well-known/assetlinks.json`, `afnews://` handling and
      bot identity (`AfghanistanNewsBot`) migrated or retired.
- [ ] **Signing material**: Android release keystore +
      `keystore.properties`/env secrets located in secure storage
      (not only in CI secrets of the old repo) before repo loss.
- [ ] **Data**: any production Postgres/SQLite DB exported and
      imported (JSONL) or formally declared disposable;
      `cmd/migrate-data` gap (A5) closed if a real DB exists.
- [ ] **Config/secrets inventory**: admin seed/session key, FCM
      project, CORS origins re-created in unified config; old
      values rotated if they ever lived in the repo/CI.
- [ ] **Contracts/docs archived**: openapi.yaml, admin-api.md,
      deployment/runbook/security docs copied or superseded.
- [ ] **Live proof**: unified news serving real headlines +
      console mutation + reader on Ali's machine (live-proof
      rule), then Ali's explicit delete approval.

## D. Deletion checklist — mr-scanner

- [ ] **APK analyzer decision**: port `ApkStaticAnalyzer` family
      (B4) into unified (CLI `apk` + report) **or** Ali accepts
      losing it. Largest non-excluded gap.
- [ ] **cdnedge** finished or accepted partial (last in-scope
      plugin, B1).
- [ ] **History store**: scan history/diff/reverify/export-by-id/
      holes/checkpoint CLI surface (B2) implemented over a real
      store, or accepted as last-report-only. `/admin/scan/history`
      currently returns empty — do not delete on that basis.
- [ ] **CIDR/batch scope accepted**: capped (≤1024) vs original
      unbounded streaming + host-file batch + resume/profile —
      Ali confirms the safer cap is the intended final behavior.
- [ ] **Excluded scope acknowledged in writing**: 9 bypass/
      injection/zero-rate plugins + FragmentingSocket + cellular
      stack (SIM binding, operator detection, zero-rate packs)
      are permanently dropped with the repo; reviving cellular
      later needs Ali's Android phone/SIM and a new build.
- [ ] **Android decision made by Ali**: native app (5 tabs,
      foreground service, WorkManager re-verify, creator links)
      rebuilt or desktop-only accepted as final.
- [ ] **Release artifacts preserved or dropped**: `dist/` APKs
      v2.0.0–v2.3.0 + source archives + SHA256SUMS + SPECS
      archived with checksums, or Ali accepts their loss.
- [ ] **Signing**: release signing config/keystore located in
      secure storage; committed `debug.keystore` treated as
      compromised-for-release (never reuse) and not migrated.
- [ ] **Docs knowledge archived**: `docs/omega-master.md`,
      CHANGELOG, crash-fix notes copied or superseded by
      traceability/inventory.
- [ ] **Live proof**: unified scanner audit + catalog on Ali's
      machine against a host he names (real named-host tier is
      his explicit choice; loopback proof already done), then
      Ali's explicit delete approval.

## E. Bottom line

- **afghanistan-news**: logic ✅ (63/72 traceability rows,
  ingestion/public/admin/console/reader-equivalent complete);
  deletion blocked by HTTP mutation+static transport, worker
  loop, FCM credentials, native-APK decision, and preserving
  the 676-feed pack + signing/domain assets.
- **mr-scanner**: in-scope plugins 36/37 ✅, catalog/CLI core ✅;
  deletion blocked by the APK analyzer (✕), history/diff/resume
  surface (◐), cdnedge (◐), Android/cellular decisions, and
  dist-artifact preservation. The 9 excluded plugins are a
  deliberate permanent drop, not a gap.
