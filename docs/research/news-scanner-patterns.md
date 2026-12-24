# R5 — News ingestion + defensive network scanning patterns

> Research only, 2026-12-21. No source edited, no push. Scope: Afghanistan
> news (fa/ps) + scanner (35 checks), native Rust, licence-respecting,
> **defensive / own-network only** for scanning. Patterns are re-implemented
> from ideas/algorithms, never copied from copyleft code or data files.

## خلاصهٔ فارسی

خبر فعلی از قبل قوی است: RSS/Atom/OPML، دریافت شرطی (ETag)، عقب‌نشینی
(backoff)، طبقه‌بندی fa/ps و ولایت‌ها، خوشه‌بندی بر اساس عنوان، خبر فوری و
روندها. کمبود اصلی: **متن کامل مقاله، خوشه‌بندی معنایی روی متن، و قوانین
هشدار کاربر**. اسکنر فعلی هم DNS/TLS/پورت/هدر و کاتالوگ یافته‌ها را دارد؛
کمبود اصلی: **نگهبانی پیوسته** است — انقضای گواهی، تغییر DNS/محتوای صفحه،
و uptime با هشدار — نه اسکن تهاجمی بیشتر. پنج اولویت اول در انتهای سند است.

## 1. Baseline already present (do not rebuild)

| Area | Already in tree |
|---|---|
| News ingest | RSS 2.0/Atom/RDF + OPML (`news/src/lib.rs`, `opml.rs`), SSRF-guarded fetch, ETag/Last-Modified conditional GET, retry/backoff, circuit breaker, per-domain rate limit (`fetch.rs`), poll tiers + feed health (`pipeline.rs`) |
| News meaning | fa/ps normalization (ZWNJ, Arabic-script variants), multi-topic classify, province detection, opportunity extraction (`normalize.rs`, `classify.rs`) |
| News dedup/cluster | Canonical-URL + GUID + title-fingerprint dedup; near-duplicate title containment/Jaccard clustering, cluster coverage/source count/representative, trending, breaking score, notifications inbox, push registry/FCM payload (`store.rs`, `api.rs`) |
| Scanner | DNS consistency across resolvers, TCP probing, HTTP banner/header/cookie audit, TLS inspection with X.509 validity/SAN/issuer + days-remaining, sensitive ports, fingerprint, log-odds confidence, calibrated severity catalog, JSON/CSV export with redaction (`scanner/src/*`) |

Gap framing: news = *depth of article + user rules*; scanner = *time*
(repeated watching + diff + alert), not more one-shot probes.

## 2. News patterns

### 2.1 Miniflux / FreshRSS (feed-reader discipline)
- **Adaptive polling:** interval from observed publishing rate (Miniflux
  `entry_frequency`, ~5 min–24 h) + honour `Cache-Control`/`Expires`,
  `Retry-After`; batch scheduler with per-feed `next_check_at`. We have poll
  tiers/backoff; missing: derive tier automatically from entry cadence and
  persist per-feed stats (last success, error count, avg interval) as a
  visible feed-health page. FreshRSS adds **WebSub** push for instant updates
  where hubs exist — optional, low yield for Afghan sources; skip first.
- **Per-feed rules:** block/keep regex, rewrite rules, tracker-parameter and
  tracking-pixel stripping (Miniflux, Apache-2.0 — patterns safe to adopt).
  For us: per-source fa/ps cleanup rules + `utm_*` stripping in canonical URL.
- **Scraper rules / feed manufacture:** Miniflux CSS-selector refetch;
  FreshRSS XPath/JSON-to-feed for sites with no feed (AGPL-3.0 — idea only,
  write our own). High value in Afghanistan where many outlets lack feeds:
  a declarative `source pack` entry `{url, item_selector, title_selector,
  link_selector, date_selector}` parsed by our own tiny selector engine.
- **Saved search → virtual feed:** FreshRSS user queries become feeds/OPML.
  Maps directly to alerting rules (§2.5).

### 2.2 GDELT (external corroboration, not a source of truth)
DOC 2.0 API: keyless GET, article list/timeline/tone, 65 machine-translated
languages, 15-min cadence, ≤250 records/query, ~3-month window (up to 1 y),
no article full text, shared infrastructure (429s common — cache + backoff,
≥5 s between calls). Terms: free for any use incl. commercial **with
citation + link**; article copyright stays with publishers.
Use: optional, off-by-default *corroboration lane* — query province/event
terms, count distinct domains to confirm a breaking cluster, and discover
sources we don't ingest. Never republish GDELT text (there is none) and
label provenance `gdelt` in the store. Effort small; value medium (coverage
of international pickup of Afghan events), risk = flaky rate limits.

### 2.3 Clustering / dedup: SimHash + MinHash (upgrade, not replace)
Current title-only clustering misses same-story/different-headline and
wire-copy republication. Add body-level fingerprints once full text exists:
- **SimHash-64** over weighted normalized fa/ps tokens (title ×3, body ×1,
  stopwords removed): Hamming ≤3 = near-duplicate candidate; split into
  4×16-bit blocks for candidate lookup (pigeonhole) instead of O(n²).
  Tiny (8 B/article), ideal first step, pure arithmetic — no licence issue.
- **MinHash** (e.g. 64×u32 over word 3-shingles) estimates Jaccard for
  partial overlap/quoted wire text; verify SimHash candidates with exact
  Jaccard/containment before merging clusters. 256 B/article — add only if
  SimHash precision proves insufficient on real fa/ps data.
- **Story clustering proper:** cluster = SimHash/Jaccard match **within a
  time window** (e.g. 48 h) + shared entities (province, named persons);
  keep cluster timeline (first seen, source count over time) — that curve,
  not a static count, is the breaking/trending signal. Guard against
  chaining (A~B, B~C, A≁C) by comparing to cluster representative, as now.
- fa/ps specifics: normalize ي/ی, ك/ک, ة/ه, ZWNJ, digits (۰-۹/٠-٩/0-9),
  Pashto letters (ټ ډ ړ ږ ښ ڼ) preserved, strip diacritics/tatweel before
  shingling — reuse `normalize.rs` so fingerprints match search behaviour.

### 2.4 Full-text extraction (readability / trafilatura patterns)
Both Apache-2.0; re-implement the heuristic natively (or evaluate a Rust
crate's licence first — a Rust trafilatura port exists, Apache-2.0):
1. Prefer structured data: JSON-LD `articleBody`, OpenGraph, `<article>`,
   `itemprop=articleBody` — cheap and precise on news sites.
2. DOM scoring: candidate blocks scored by text length, paragraph count,
   comma/period density, link-density penalty, class/id hints
   (`article|content|story|متن|خبر` positive; `nav|footer|sidebar|related|
   تبلیغ` negative); propagate score to ancestors; take top candidate +
   qualifying siblings. Trafilatura adds fallback cascade + metadata
   (author/date/tags) extraction — copy the *cascade shape*: structured →
   selector rule (per-source) → scored DOM → summary-only.
3. Per-source selector override (Miniflux scraper rule) beats heuristics.
Store: `full_text`, `extraction_method`, `extracted_at`, word count; keep
summary fallback and link-out. Respect robots/terms, rate-limit per domain,
cache; extraction is for reading/search/clustering inside the tool, not
republishing full text publicly. This unlocks §2.3, better classify,
search, and offline reading — highest-leverage news item.

### 2.5 Alerting rules (missing)
Declarative rules evaluated on ingest, one notification per cluster:
`{keywords_any/all (fa/ps/en), province, category, source_min_count,
breaking_min_score, quiet_hours, channel}` → channels: in-app inbox
(exists), webhook, Telegram/ntfy-style generic POST (user-configured URL,
no bundled credentials). Add dedup window + rule test/preview against the
last 7 days before enabling. Same engine serves scanner alerts (§3.4).

## 3. Scanner patterns (defensive / own-network only)

Guardrails for everything below: explicit target allowlist owned/authorized
by the user, rate caps, no credential guessing, no exploitation, no
internet-wide scanning, findings phrased as fixes. ZGrab2/ZMap-style
internet-scale measurement is **out of scope**; only its handshake-banner
idea (one polite protocol greeting per open port, parse banner, stop) is
borrowed for own hosts.

### 3.1 Nmap / Nuclei / ZGrab patterns worth adopting
- **Nmap (NPSL — do NOT copy code, `nmap-service-probes`, or OS DB; the
  licence treats embedding/reading its data files as derivative):** adopt
  only generic ideas — timing templates (polite→normal), host-discovery
  before port scan, service banner → product/version parse, scan diff
  (`ndiff` idea: compare two reports, show opened/closed/changed).
- **Nuclei (MIT; templates have their own licences — write our own checks):**
  declarative check definitions `{id, severity, matcher, remediation fa/en}`
  — our catalog already does this; extend with matcher types
  (status/header/body-contains/TLS-field/DNS-field) so new defensive checks
  are data, not code, each with a fixture test. No exploit templates.
- **ZGrab2 (Apache-2.0):** structured per-protocol handshake output
  (TLS cert chain, HTTP headers, SSH banner) as JSON evidence — mirrors our
  export; add SSH/SMTP/FTP banner grab on own hosts only.

### 3.2 TLS + Certificate Transparency monitoring (missing watch)
We parse one cert on demand. Add a **watchlist**: for each owned domain,
scheduled re-inspection → alert at 30/14/3 days to expiry, on issuer/SAN/
serial change, self-signed or hostname-mismatch appearance. **CT monitoring**
(passive, no packets to target): poll crt.sh JSON (or a CT log directly)
for owned domains → alert on *new* certificate / unknown subdomain /
unexpected issuer (shadow IT, mis-issuance, lookalike prep). Cache with
backoff; crt.sh is a free third-party service, not a dependency to hammer.
Also check CAA records so only expected CAs may issue.

### 3.3 DNS monitoring (missing watch)
Scheduled snapshots of A/AAAA/CNAME/MX/TXT(SPF/DMARC)/NS/CAA/SOA serial for
owned domains; diff → alert on change (hijack, accidental edit, dangling
CNAME = takeover risk). Add: DNSSEC validation status (AD flag / DS+DNSKEY
presence), SPF/DMARC policy strength checks, resolver-consistency already
present becomes a *trend*, not a one-shot. All read-only queries.

### 3.4 Uptime monitoring (Uptime Kuma patterns, MIT — ideas only)
Monitor types to adopt, in order: HTTP(S) status + keyword/JSON assertion,
TCP port, DNS record equals expected, TLS-expiry (above), push/heartbeat
(dead-man's switch for the user's own cron/backup jobs). Core semantics:
heartbeat history (up/down + response ms), retries before alerting
(flap suppression), maintenance windows, uptime % 24 h/7 d/30 d, status
page (local/LAN first), notification fan-out via generic webhook +
Telegram/ntfy/email as user-configured. Store heartbeats in the existing
store style; downsample old data. This converts scanner from audit tool to
guardian of the user's own sites — likely the most-used scanner feature.

### 3.5 Change detection (missing)
changedetection.io pattern (Apache-2.0 code, but note its extra commercial
hosting terms — re-implement, don't embed): watch URL + optional CSS
selector → normalized text snapshot → word-level diff → alert only on
trigger/ignore-filtered change (ignore dates, counters, ads). Uses: own
site defacement check, government/announcement pages, price/notice pages.
Reuse news extraction (§2.4) for text normalization; same snapshot/diff
engine serves DNS/TLS watches (§3.2–3.3). Respect robots/terms, ≥5 min
intervals by default.

## 4. Ranked backlog (value / effort)

Effort: S ≤1 day, M = days, L = week+. Value 1–5 for Ali's fa/ps news +
own-network use.

| # | Capability | Value | Effort | Licence note |
|---|---|---|---|---|
| 1 | Full-text extraction cascade + per-source selector (§2.4) | 5 | M | Readability/trafilatura Apache-2.0; own implementation |
| 2 | Cert-expiry + TLS-change watch with 30/14/3-day alerts (§3.2) | 5 | S | Own code; reuses existing X.509 parser |
| 3 | Uptime monitors: HTTP keyword, TCP, DNS-equals, heartbeat history, flap suppression (§3.4) | 5 | M | Uptime Kuma MIT patterns |
| 4 | Alert-rules engine shared by news + scanner, webhook/Telegram/ntfy (§2.5) | 5 | M | Own code |
| 5 | SimHash-64 body fingerprint + block index, Jaccard verify (§2.3) | 4 | S–M | Algorithms public domain in practice |
| 6 | DNS snapshot/diff watch + SPF/DMARC/CAA/DNSSEC checks (§3.3) | 4 | M | Own code, read-only DNS |
| 7 | Page change detection with selector + ignore filters (§3.5) | 4 | M | changedetection.io Apache-2.0 + extra terms — re-implement |
| 8 | Feed-manufacture source pack (XPath/CSS-lite) for no-feed outlets (§2.1) | 4 | M | FreshRSS AGPL — idea only |
| 9 | Adaptive polling from entry cadence + feed-health view (§2.1) | 3 | S | Miniflux Apache-2.0 patterns |
| 10 | CT monitoring via crt.sh for owned domains (§3.2) | 3 | S | Public CT data; be polite to crt.sh |
| 11 | Scan-report diff (opened/closed/changed since last audit) (§3.1) | 3 | S | ndiff idea only; Nmap NPSL — no data/code |
| 12 | Declarative matcher checks (data-driven catalog) (§3.1) | 3 | M | Nuclei MIT; write own templates |
| 13 | GDELT corroboration lane, off by default (§2.2) | 3 | S | Free with citation+link; publisher copyright unchanged |
| 14 | MinHash signatures for partial-overlap clustering (§2.3) | 2 | M | Only if SimHash insufficient |
| 15 | WebSub push ingestion (§2.1) | 2 | M | W3C spec; low hub coverage for target sources |

Explicitly rejected: Nmap probe/OS databases and masscan/ZMap-style
internet-wide scanning (licence + scope), exploit/vuln templates,
credential testing, copying FreshRSS/changedetection.io code.

## 5. Top-5 (پنج اولویت اول)

1. **استخراج متن کامل** — آبشار JSON-LD → سلکتور منبع → امتیازدهی DOM؛
   کلید خوشه‌بندی، جست‌وجو و خواندن آفلاین.
2. **نگهبان انقضای گواهی TLS** — هشدار ۳۰/۱۴/۳ روزه + تغییر issuer/SAN
   برای دامنه‌های خود کاربر؛ با پارسر فعلی، تلاش کم.
3. **مانیتور uptime** — HTTP+کلمه‌کلیدی، TCP، DNS، تاریخچهٔ heartbeat و
   سرکوب هشدار کاذب؛ اسکنر را از ابزار یک‌باره به نگهبان تبدیل می‌کند.
4. **موتور قوانین هشدار مشترک** — خبر (کلیدواژه/ولایت/منبع) و اسکنر
   (قطعی/انقضا/تغییر) با webhook/تلگرام/ntfy و یک هشدار برای هر خوشه.
5. **SimHash-64 روی متن fa/ps** — خوشه‌بندی داستان واقعی فراتر از عنوان،
   با تأیید Jaccard و پنجرهٔ زمانی ۴۸ ساعته.
