# Traceability — afghanistan-news → unified `crates/news` (wave 19)

Source clone: `~/workspace/projects/repo-unification-review/afghanistan-news`
(Go backend + editorial console + web preview + Android reader +
676-feed OPML pack v0.3). Target: `crates/news` (`unified-news`)
inside the unified Rust tool, plus its existing wiring in
`crates/unified` (CLI `news …`, `/api/v1/news/headlines|search`).

**Completion rule (Ali, wave 17):** a row is complete when it is
either an exact equivalent **or** a summarized, better/stronger
compatible equivalent, with test and/or live proof named in the
row. Partial/missing rows name the owner lane. Persian/Pashto is
content data only; product strings are English-only.

**Proof tiers:** `unit` = targeted Rust test in `crates/news`;
`fixture` = local fixture-server integration test; `live` = real
network run through the production path (wave examples);
`contract` = shape asserted against the Go/OpenAPI contract;
`none` = no proof yet.

## Score

Denominator = 72 feature rows below (grouped by surface, one row
per user/operator-visible capability, not per function).

| Surface | Rows | Complete (exact or better) | Partial | Missing |
|---|---:|---:|---:|---:|
| Ingestion / worker | 14 | 14 | 0 | 0 |
| Public API (`/v1/*`) | 16 | 15 | 1 | 0 |
| Editorial / admin API | 14 | 14 | 0 | 0 |
| Editorial console + web preview UI | 4 | 3 | 1 | 0 |
| Android reader (web-reader equivalent) | 14 | 12 | 2 | 0 |
| Platform / deployment | 10 | 9 | 0 | 1 |
| **Total** | **72** | **67 (93%)** | **4 (6%)** | **1 (1%)** |

- **In-scope for `crates/news` (ingestion + public API + admin +
  console + reader equivalent): 58/62 = 94% complete**; remaining
  partials are HTTP route mapping and static serving
  (`crates/unified`) plus FCM delivery (credentials/Android).
- Android rows count the **Android-equivalent web reader**
  (summarized equivalent per the completion rule), not a native
  APK: APK packaging (5.14) is now partial (installable PWA asset
  table + concrete TWA plan + assetlinks builder in-crate; no APK
  exists) and FCM delivery (5.9) is partial (payload/delivery
  engine mock-proven, credential fail-closed; no Firebase project).
  Feature-equivalent ≠ APK shipped.
- The missing mass is deliberately outside this crate: the
  Android reader app itself (7 missing + 5 partial rows, owner: Android lane — it
  stays a separate client of this API, as in the source repo) and
  deployment packaging (owner: unified/platform lane). Counting
  those against `crates/news` would be dishonest in both
  directions, so both numbers are reported.

Wave 17 delta: +3 rows completed (admin auth/roles, activation
waves, push preview/send planning), +4 rows upgraded partial →
complete (feed registry CRUD, audit/import history,
dashboard/metrics/health, home curation), tracked-ingest
autodiscovery closed. New module `crates/news/src/admin.rs`;
`api::home_with_topics` + source diversity; pipeline tracked
autodiscovery. Public items 338 → 390 (grep count), lines
18,414 → 19,460 (src+tests+examples incl. `wave17_live`).

Wave 19 delta: +4 rows completed (worker scheduler core 6.4,
env config 6.5, migrate/seed 6.6, backup/restore 6.7), 5.14
missing → partial. New modules `worker.rs` (config fail-closed,
tick plan wave/tier/domain-cap/budget, leases, tick + bounded run
loop over the tracked pipeline, state persistence), `fcm.rs`
(service-account parse redacted/fail-closed, delivery engine +
scripted mock, response classification), `pwa.rs` (manifest with
icons, service worker v2, offline page, icon, asset table, TWA
APK plan, assetlinks builder), `platform.rs` (checksummed backup
bundle excluding users/tokens, seed fixtures, legacy JSON
migration). Console/reader JSON data APIs + reader action API in
`console.rs`. Proof: unit + loopback tick + `wave19_worker_fcm_pwa`
example (below).

Wave 18 delta: +13 rows completed. New module
`crates/news/src/console.rs`: admin user store (salted iterated
hash, seed/upsert/disable with last-super-admin lockout guard,
no-oracle authenticate), `ConsoleState` view + role-checked
audited mutation dispatcher (feed/article/cluster/OPML/push/
user/activation actions, denial+failure audited), console HTML
for all 11 views, and the Android-equivalent web reader
(onboarding, sections, article reader, saved/offline + cache
prune, search+recents, provinces/sources, notifications,
settings, sync plan, deep links, PWA manifest/service worker).
English UI; fa/ps content escaped with `dir="auto"`. Live proof
`wave18_live` (below).

## 1. Ingestion / worker (Go `backend/internal/{ingest,feed,push}`)

| # | Source feature | Unified implementation | Status | Proof |
|---|---|---|---|---|
| 1.1 | OPML 2.0 pack parse (676 feeds, 37 folders, categoryKey/language/scope/priority/sourceType) | `opml::parse_opml`, caps (10k feeds/32 depth/8 MiB), canonical dedup | Better (caps + canonical dedup) | unit |
| 1.2 | OPML import reconcile: insert new, update import-owned metadata, flag absent `needs_review`, never overwrite runtime fields; dry-run default | `opml::import_opml` + `api::opml_import/export` + `admin::ImportHistory` (dry-run vs committed, latest version) | Better-equivalent (absent feeds reported, not flagged in-pack; runtime state lives in `FeedState`, structurally unoverwriteable) | unit |
| 1.3 | Scheduler: poll tiers BREAKING 3m/HIGH 5m/NORMAL 12m/SLOW 30m/OPPORTUNITY 60m, backoff+jitter, leases | `pipeline::PollTier`, `next_poll_delay`, `FeedState::due/record_*`; wave-19 `worker::WorkerScheduler` (tick plan, leases with TTL/owner, per-domain cap, bounded run loop) | Better-equivalent | unit + loopback tick |
| 1.4 | SSRF-guarded conditional GET (ETag/If-Modified-Since, dial+redirect re-check, quarantine) | `fetch::fetch_url/check_url/check_ip` (special-purpose v4/v6 ranges, FQDN shape), validators in `FeedState`, health `QUARANTINED` | Better (stricter ranges than Go) | unit + live |
| 1.5 | Per-domain concurrency, circuit breaker, rate limit | `fetch::CircuitBreaker`, `DomainRateLimiter`, shared across `ingest_pack_tracked` | Exact | unit + fixture |
| 1.6 | Parsers RSS 2.0 / RSS 1.0 RDF / Atom, HTML sanitizer, normalizer | `lib::parse_feed_report` (+ JSON Feed, sitemap, Google-News sitemap — beyond Go), typed media, `normalize::*` | Better | unit + live |
| 1.7 | Feed autodiscovery fallback (not in Go; wave 16/17 addition) | `lib::discover_feed_links`, `pipeline::ingest_url` **and** `ingest_url_tracked` (wave 17) | Better (new capability) | fixture |
| 1.8 | Dedup GUID → canonical URL → content hash → title ≤48h → cluster | `store::NewsDb::ingest_items`, `normalize::{canonicalize_url,content_hash,title_fingerprint}` | Exact | unit + live (re-ingest 0 inserted) |
| 1.9 | Story clustering incl. cross-language fa/ps/en | `simhash::*` (anchors: event/place/number/date), labelled corpus 49 items P/R/F1 1.000 | Better (Go: topic-key only) | unit (cluster_quality) |
| 1.10 | Classifier: category + 34 provinces, opportunity extraction (jobs/tenders) | `classify::classify_article`, `extract_opportunity`, folder-category mapping | Exact | unit |
| 1.11 | Deterministic breaking rule (score + qualifying signal + per-feed/run cap) | `pipeline::{breaking_score,decide_breaking}`, safety category | Exact | unit |
| 1.12 | Push enqueue on breaking: dedup + hourly/daily throttle (6/h, 40/d), topic routing | `admin::PushLedger::send` (dedup 409, throttle 429), `api::push_topic_for`, `api::fcm_message` | Better-equivalent (decision+ledger; sending = FCM owner) | unit + live dry-run |
| 1.13 | Feed health events, health score, stale/empty detection | `pipeline::FeedState` (HEALTHY/EMPTY/STALE/DEGRADED/RATE_LIMITED/…), `api::feed_health(_detail)` worst-first + retry explanation | Better | unit |
| 1.14 | Full-text extraction enrichment (Go phase C, not in source) | `extract::*` (JSON-LD/selector/DOM scoring, quality score), `pipeline::enrich_*` | Better (new capability) | unit |

## 2. Public API (Go `contracts/openapi.yaml`, `/v1/*`)

All handlers are pure functions in `api.rs`; HTTP route mapping is
`crates/unified` (currently only `/api/v1/news/headlines|search`
wired — row 2.16).

| # | Endpoint | Implementation | Status | Proof |
|---|---|---|---|---|
| 2.1 | `GET /v1/home` curated sections | `api::home` + wave-17 `home_with_topics`: source diversity (max 1 consecutive), digest exclusion of non-editorial-only items, expired-job filter, personalized topic sections | Exact (wave 17 closed diversity/topics/jobs gaps) | unit + live |
| 2.2 | `GET /v1/articles` cursor pagination + filters/sort | `api::list_articles`, `store::ArticleQuery` (category/province/language/source/breaking/featured/scope/date, cursor) | Better (more filters) | unit + contract |
| 2.3 | `GET /v1/articles/{id}` attribution/cluster coverage | `api::get_article`, `article_json` | Exact | unit |
| 2.4 | `GET /v1/articles/{id}/related` | `api::related_articles` (cluster coverage first) | Exact | unit |
| 2.5 | `GET /v1/search` | `api::search_articles(_ranked)`, operators (`~fuzzy +required source: lang: category: province: after:/before: has: is:`), phrases/exclusions, fa/ps folding, stemming; facets + suggestions beyond Go | Better | unit + live |
| 2.6 | `GET /v1/categories` | `api::categories` (30, English display names) | Exact | unit |
| 2.7 | `GET /v1/provinces` + `/{id}/articles` | `api::provinces` (34 + recent counts), `province_articles` | Exact | unit |
| 2.8 | `GET /v1/sources` + `/{id}` transparency/trust | Wave 17 `admin::sources_registry`: operator pack is the registry (canonical type, Go trust weight + transparency label, website/language/wave) merged with public article counts; store-only sources honestly `UNKNOWN`. `api::sources/source_by_id` remain the no-pack fallback | Better-equivalent | unit |
| 2.9 | `GET /v1/clusters/{id}` | `api::cluster_articles` + editorial `list_clusters/cluster_detail/merge/split/dedup_report` beyond Go | Better | unit |
| 2.10 | `GET /v1/notifications` breaking inbox | `api::notifications` (per-cluster dedup) | Exact | unit |
| 2.11 | `GET /v1/rss.xml` | `api::rss_xml` (RFC 822 dates, XML-safe) | Exact | unit |
| 2.12 | `GET /v1/trending` window, distinct publishers | `api::trending` (recency-decayed, embargo-aware) | Better | unit |
| 2.13 | `GET /v1/feed-pack/version`, `GET /v1/config` | `api::feed_pack_version` (+ `admin::ImportHistory::latest_committed_version`), `api::server_config` | Exact | unit |
| 2.14 | `POST /v1/push/register`, `DELETE …/registrations/{id}` | `api::PushRegistry` (token hashed, idempotent, topic sanitization, persistence JSON) | Better (raw token never stored) | unit |
| 2.15 | ETag/304 caching, error envelope, rate limiting | `api::{etag_for,if_none_match_matches}`, `ApiError::envelope`; rate limit = transport owner | Better-equivalent | unit |
| 2.16 | HTTP transport for all `/v1/*` routes | `crates/unified` wires headlines/search only; handlers ready for the rest | Partial — owner: crates/unified (route mapping, no news-crate work left) | fixture (live_api) |

## 3. Editorial / admin API (Go `/admin/api/*`, `contracts/admin-api.md`)

| # | Endpoint / feature | Implementation | Status | Proof |
|---|---|---|---|---|
| 3.1 | Login/logout/me, signed session cookie, role matrix (SUPER_ADMIN/EDITOR/SOURCE_MANAGER/VIEWER) | Wave 17 `admin::{can,issue_session,verify_session,me}` — same wire format `b64url(claims).b64url(HMAC-SHA256)`, constant-time verify, fail-closed roles. Password verification/storage = transport owner | Better-equivalent | unit |
| 3.2 | Dashboard stats, top failing domains, recent imports/pushes | Wave 17 `admin::dashboard` (Go `DashboardStats` shape + editorial stats) | Exact | unit + live |
| 3.3 | Feed registry list (q/health/sourceType/enabled, offset+total) | Wave 17 `admin::list_feeds` (enabled expressed as activation wave) | Better-equivalent | unit |
| 3.4 | Feed create / detail / patch / remove | Wave 17 `admin::{create_feed,feed_detail,update_feed,remove_feed}` (SSRF-checked, canonical-duplicate 409) | Exact | unit |
| 3.5 | Feed test (fetch+parse diagnostics, no writes) | `pipeline::ingest_url` into a scratch `NewsDb` + `feed_body_warning`; `api::feed_health_detail` retry explanation | Better-equivalent | fixture |
| 3.6 | Feed history / health events | `api::feed_health(_detail)` over `FeedState` counters | Better-equivalent (summarized counters, not event rows) | unit |
| 3.7 | OPML import dry-run/commit + import history | `api::opml_import` + wave-17 `admin::ImportHistory` | Exact | unit |
| 3.8 | Article moderation list/detail/patch (breaking/status/category/province) | `api::{create_article,get_article_editorial,update_article,delete_article,review_article(s)_bulk,review_queue,editorial_duplicate_check}`, scheduled publish + expiry, optimistic concurrency, edit audit history | Better | unit |
| 3.9 | Push preview (audience + throttle headroom) | Wave 17 `admin::PushLedger::preview` | Exact | unit + live |
| 3.10 | Push send (confirm, duplicate 409) + events list | Wave 17 `admin::PushLedger::{send,list}` — honest `DRY_RUN` without FCM credentials, `QUEUED` with; wave-19 `fcm::FcmDelivery` engine (mock-proven, token/credential fail-closed); real send needs Firebase project + OAuth token minting | Better-equivalent | unit + live dry-run |
| 3.11 | Audit log (limit/offset/entity) | Wave 17 `admin::AuditLog` (bounded, JSON persistence) + per-article edit history in store | Exact | unit |
| 3.12 | Reference (categories+provinces dropdowns) | Wave 17 `admin::reference` | Exact | unit |
| 3.13 | Activation waves 1–4 (core/discovery/selected/long-tail) | Wave 17 `admin::{feed_wave,activation_waves,activation_plan}` with Go `mapPriority`/`ParseSourceType` semantics; enabled-flag persistence = store owner | Better-equivalent | unit + live |
| 3.14 | Admin user management (seed/upsert/list users) | Wave 18 `console::AdminUserStore`: seed-first-super-admin, upsert, disable/enable with last-super-admin lockout guard, salted iterated SHA-256 (versioned format), no-oracle authenticate, list without hash/salt, JSON persistence | Better-equivalent (memory-hard KDF would be stronger; format is versioned for migration) | unit |

## 4. Editorial console + web preview UI (Go `admin/`, `app/`)

| # | Feature | Implementation | Status | Proof |
|---|---|---|---|---|
| 4.1 | Console views: dashboard/feeds/articles/imports/push/waves/audit/reference | Wave 18 `console::{ConsoleState::view, render_console_html}`: all 11 views (incl. users/health/metrics) as English HTML + JSON, forms carry `data-action` mutation names | Better-equivalent (serving/auth transport = crates/unified) | unit + live |
| 4.2 | Web reader preview (home/feed/search/article/saved/provinces/sources/notifications/settings/about) | Wave 18 `console::render_reader_html`: all sections + article reader, saved, onboarding, PWA manifest/service worker | Better-equivalent | unit + live |
| 4.3 | Landing / service index | Unified dashboard/API index equivalent | Better-equivalent | fixture |
| 4.4 | Static serving `/admin/`, `/app/` with traversal guard | Page generation + route parsing (traversal refused) + wave-19 console/reader JSON data APIs, reader action API, PWA asset table (path/content-type/cache) in crate; HTTP serving still unified | Partial — owner: crates/unified | unit |

## 5. Android reader (Go `android/`, Kotlin/Compose/Room, minSdk 21)

Wave 18: rows below are the **Android-equivalent web reader**
in `console.rs` (summarized equivalent). A native APK remains a
separate client if Ali ever wants one; FCM delivery and APK
signing are the only Android rows not closed by the equivalent.

| # | Feature | Status | Proof / note |
|---|---|---|---|
| 5.1 | Onboarding (bundled OPML 676 sources/37 groups, language choice, optional server URL) | Better-equivalent: `console::reader_onboarding` (sources/groups/languages/server-URL rule) + onboarding route | unit + live |
| 5.2 | Home / Afghanistan / World / Categories / More bottom navigation | Better-equivalent: reader nav + routes (home/Afghanistan/world/categories/more/saved/search/provinces/sources/notifications/settings) | unit + live |
| 5.3 | Article reader (Custom Tabs original, share, reader scale, data-saver) | Better-equivalent: article route with full text, original + share links, text scale, data-saver image suppression, related coverage | unit + live |
| 5.4 | Saved/bookmarks + offline items (Room) | Better-equivalent: `ReaderState` saved/offline ids, JSON persistence, service-worker cache of saved pages | unit |
| 5.5 | Search UI + recent searches | Better-equivalent: search route + recent searches (deduped, capped) over §2.5 | unit |
| 5.6 | Provinces / Sources directories | Better-equivalent: provinces + sources reader routes | unit |
| 5.7 | Notifications inbox UI | Better-equivalent: notifications route over §2.10 with seen watermark in state | unit + live |
| 5.8 | Settings (language fa/ps/en, theme, text scale, cache budget, server URL test/save) | Better-equivalent: `ReaderSettings` validation (https server URL, http loopback only) + settings route; UI English, language selects content | unit |
| 5.9 | Push: FCM service, topic catalog (breaking/province/jobs), token sync worker | Partial — registry/topics/message shape exact; wave-19 `fcm.rs` delivery engine mock-proven (sent/quota/unregistered/invalid/transport classified, no-credential dry-run, expired-token refusal, redacted credentials); real delivery needs Ali's Firebase project + OAuth minting, Android FCM service needs the APK wrapper | unit + mock |
| 5.10 | Background sync (Refresh 30m, PushSync 24h, CacheCleanup 12h WorkManager) | Better-equivalent: `ReaderState::sync_plan` (same intervals, due flags); actual background execution is the browser/OS | unit |
| 5.11 | Offline-first cache (Room entities/DAOs, HTTP cache eviction on server change) | Better-equivalent: offline ids + cache-budget prune (bookmarks survive eviction) + service worker | unit |
| 5.12 | Deep links (article/province/search/saved, breaking intent) | Better-equivalent server-side: `app://article/{id}` deep links emitted in push preview/send; Android intent handling missing | unit |
| 5.13 | fa/ps/en localization, RTL | Product English-only by owner rule; fa/ps content data + search folding preserved. Android fa/ps UI strings intentionally not ported | unit (english-gate) |
| 5.14 | APK build/signing (arm32+arm64, API 21–36, R8) | Partial — wave-19 `pwa.rs`: installable PWA asset table (manifest icons/service worker v2/offline/icon), concrete TWA packaging plan with owners, validated `assetlinks.json` builder; no APK/AAB exists, signing/domain/Play are Ali's | unit |

## 6. Platform / deployment

| # | Feature | Implementation | Status | Proof |
|---|---|---|---|---|
| 6.1 | `GET /health/live`, `/health/ready` | Wave 17 `admin::{liveness,readiness}` shapes; route wiring = unified | Better-equivalent | unit |
| 6.2 | `GET /metrics` Prometheus (per-health gauges, totals) | Wave 17 `admin::prometheus_metrics` | Exact | unit + live |
| 6.3 | PostgreSQL 17 + SQLite dialect parity, migrations, sequence resync | Summarized equivalent: single-file JSONL store (`store::NewsDb::open/compact`, torn-line recovery, upsert) — no DB server needed for the unified tool; multi-process Postgres scale-out not equivalent | Better-equivalent for unified scope | unit |
| 6.4 | Separate API + worker processes, Docker Compose | Better-equivalent: single binary + wave-19 `worker::WorkerScheduler` core (plan/leases/tick/run-loop, injected clock/sleep/stop); binary only spawns it | Better-equivalent | unit + loopback |
| 6.5 | Config via env (addr, DB, wave, concurrency, push caps, admin, FCM) | Wave-19 `worker::WorkerConfig::from_env_map` (wave/budget/domain cap/lease/sleep/push caps, unknown `NEWS_*` key + bad value fail closed) + `fcm::FcmCredentials::from_env_map`; addr/DB paths remain binary config | Better-equivalent | unit |
| 6.6 | `cmd/migrate-data`, `cmd/seed-fixtures` | Wave-19 `platform::{seed_fixtures,migrate_legacy_json}`: deterministic idempotent seed through the pipeline; legacy JSON export migration with invalid-row counting + dedup (raw SQLite needs JSON export first, stated) | Better-equivalent | unit |
| 6.7 | Backup/restore scripts + drill | Wave-19 `platform::{export_backup,restore_backup,verify_backup}`: SHA-256-checksummed bundle (articles/pack/states/audit/imports/push ledger; users + device tokens excluded), tamper/version/cap refusal, verify drill | Better-equivalent | unit |
| 6.8 | Acceptance suite (48 checks) + Go tests (91) | Rust: 152 unit + 2 cluster-quality + 1 live-api fixture, 2 ignored live; wave examples 14–19 | Better-equivalent | unit + fixture + live |
| 6.9 | Bug monitor (particle-level failure recording) | `monitor::*` + `*_with_monitor` variants across api/pipeline/fetch — beyond Go slog/metrics | Better | unit |
| 6.10 | Currency/fuel rates from dedicated provider (phase C, never from headlines) | Not implemented in source or unified; rule preserved (no headline parsing) | Missing — owner: future data-provider decision (Ali) | none |

## Bundled sources health (live)

`bundled::bundled_pack` = 7 vetted sources (BBC Persian fa, BBC
Pashto ps, Khaama Press en, Ariana News en, BBC Asia en, BBC
World en, Al Jazeera en); the full 676-feed pack imports via
OPML. Health is probed through the production tracked pipeline
(`probe_bundled_health`), never a side channel.

Live run 2026-12-23 (`crates/news/examples/wave17_live.rs`,
exit 0, `all_ok: true`): **7/7 bundled sources HEALTHY (score
100, HTTP 200)** — BBC Persian fa 29/29 inserted, BBC Pashto ps
14/14, Khaama Press en 20/20 (**recovered**; it served HTML in
wave 16), Ariana News en 20/20, BBC Asia en 17/17, BBC World en
36 seen/31 inserted, Al Jazeera en 25/25. Store: 156 articles;
9 clustered inserts, 3 of them cross-language (fa/ps/en anchor
bridge proven live). Dashboard over the live store: 7 feeds,
156 articles (all <24h), `feedsByHealth {HEALTHY: 7}`, no
failing domains. Activation wave 1 enables 7/7 bundled feeds.
Home: topStories 5, personalized sections 1 of 2 requested
topics had content. Push preview audience 1, send decision
`DRY_RUN` (no FCM credentials — honest, nothing sent).

## Tests (wave 19)

- `cargo test -j2 -p unified-news --lib`: **152 unit passing,
  2 ignored** (wave 18: 141; +11: worker config/plan/leases,
  worker tick+loop loopback, FCM credentials fail-closed, FCM
  delivery mock outcomes, FCM classify edges, PWA assets, APK
  plan/assetlinks, backup round-trip/tamper, legacy migration,
  console/reader data APIs). Cluster-quality + live-api fixture
  unchanged from wave 18.
- Labelled clustering unchanged: 49 items, P/R/F1 1.000.
- `scripts/english-gate.py --source`: PASS, 0 findings.

Live run 2026-12-23 (`crates/news/examples/wave18_live.rs`,
exit 0, `all_ok: true`): **7/7 bundled sources HEALTHY** (BBC
Persian fa 29/29, BBC Pashto ps 14/14, Khaama Press en 20/20,
Ariana News en 20/20, BBC Asia en 17/17, BBC World en 37 seen/
32 inserted, Al Jazeera en 25/25); 157 articles, languages
en/fa/ps. All 11 console views rendered over the live store,
duplicate-check + push-preview mutations OK, viewer push-send
denied, reader home/saved/notifications/sources/settings/article
routes rendered over real stories, `app://article/{id}` deep
link parsed.

## Remaining gaps by owner

- **crates/unified**: HTTP route mapping for `/v1/*` + `/admin/api/*`
  handlers, console/reader page + PWA asset serving, spawning
  the worker scheduler loop (all shapes/pages/assets/loop ready
  in-crate).
- **Android lane (only if a native app is wanted)**: TWA wrapper
  build/signing per `pwa::apk_packaging_plan`, FCM service.
- **crates/news** (small): sitemap-index child fetching; OAuth2
  JWT minting for FCM if a signer dependency is approved.
- **Ali / external**: Firebase project/service account, HTTPS
  domain + signing keystore + Play account for the APK,
  currency/fuel provider.
