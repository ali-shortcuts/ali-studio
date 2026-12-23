# News section — wave 16

Scope: `crates/news/**` only, plus this file. Local only, v0.1, no
GitHub. Persian/Pashto news content stays external data; product
strings are English-only; new fa/ps processing tables (event
lexicon) are stored encoded via `unified_core::encoded_text::dwords`,
the established english-gate pattern. Test fixtures containing
fa/ps content are data under test, never shipped text.

## Capability count

Metric: public items (`pub fn/struct/enum/const`, incl. methods)
across `crates/news/src/*.rs`, counted with grep.

- Before: **331**
- After: **338** (+7: `DiscoveredFeed`, `discover_feed_links`,
  `SearchQuery::is_empty`, `within_one_edit`, `DuplicateCandidate`,
  `NewsDb::editorial_duplicates`, `api::editorial_duplicate_check`)
- Lines (src + tests + examples): 16,874 -> 18,414

## Delta

### SSRF guard, stricter (`fetch.rs`)
- Special-purpose IPv4 ranges refused: AS112-v4 `192.31.196.0/24`,
  AMT `192.52.193.0/24`, deprecated 6to4 relay `192.88.99.0/24`,
  direct-delegation AS112 `192.175.48.0/24`.
- IPv6: deprecated v4-compatible `::a.b.c.d` embedded form must
  pass the IPv4 guard (`[::7f00:1]` refused); NAT64 local-use
  `64:ff9b:1::/48` (and unallocated NAT64 space) refused;
  documentation `3fff::/20`, SRv6 SIDs `5f00::/16`, port-control
  `2001:1::/48`, AMT `2001:3::/32`, AS112-v6 `2001:4:112::/48`,
  ORCHID `2001:10::/28` and ORCHIDv2 `2001:20::/28` refused.
- Hostname shape: a DNS name must be a plausible public FQDN.
  Single-label intranet names, reserved TLDs (`.onion`, `.alt`,
  `.example`, `.invalid`, `.test`, `.arpa`, plus the existing
  `.local`/`.internal`/`.localhost`/`.home.arpa`), underscore
  service labels, hyphen-edge labels, empty labels and all-numeric
  TLDs are refused. IP literals (incl. public numeric spellings)
  and punycode FQDNs still pass; the narrow wave-14 fake-IP proxy
  DNS allowance is unchanged.
- One existing proxy fixture moved from a `.test` host to
  `.example.com` because `.test` is now refused by design.

### Ingestion (`lib.rs`, `pipeline.rs`)
- Google News sitemap and plain sitemap (`<urlset>`) ingestion:
  `news:title`/`news:publication_date`/`news:name`/`image:loc`,
  slug-derived title + `lastmod` fallback, bare section URLs
  skipped; `<sitemapindex>` reported by format with child count,
  no items. Same caps/diagnostics as feed parsing
  (`format: "sitemap" | "sitemap-index"`).
- Feed autodiscovery: `discover_feed_links(html, base)` extracts
  `<link rel="alternate">` RSS/Atom/JSON feeds (resolved, deduped,
  capped, http(s) only). `pipeline::ingest_url` now falls back to
  it once when a configured feed URL serves HTML: page fetched
  once, at most 3 advertised candidates, each SSRF-checked, first
  with items ingested; `warning: "feed_autodiscovered:<url>"`
  tells the operator what to fix. Tracked ingest is unchanged.
- Typed media: an audio/video `enclosure`/`media:content` is no
  longer stored as the article image (podcast `.mp3` bug); image
  candidates qualify by `type="image/…"`, `medium="image"`, or an
  image extension when untyped; Atom image enclosures, lazy-load
  `data-src` variants and `srcset` first candidates work; 1x1
  tracking pixels are skipped.
- Channel/feed title is the display source when the caller only
  supplied a feed URL (XML and JSON Feed), instead of the raw URL.

### Clustering (`simhash.rs`, labelled corpus)
- Compound spelled-out numbers anchor as totals in en/fa/ps:
  "twenty-five", tens + conjunction + unit, "two hundred fifty",
  and compound + scale ("twenty five thousand" = 25000).
- Decimal comma: `5,8` anchors as `5.8`, not `58`; a comma is a
  thousands separator only before a full 3-digit group.
- Event lexicon extended (encoded fa/ps): protest, avalanche,
  ceasefire, deportation/returnees, polio, measles, currency.
- Labelled corpus (`tests/cluster_quality.rs`) extended by 9
  items / 4 groups: avalanche compound-number fa/en, Kabul
  protest en/fa, decimal-comma Takhar quake en/fa, an updated-toll
  pair joining the existing Herat flood cluster (12 -> 15 dead,
  homes figure unchanged), and a small-protest hard negative.

### Search (`normalize.rs`, `store.rs`, `lib.rs`)
- Operators, combinable with tokens/phrases/exclusions:
  `~token` typo-tolerant (one edit), `+token` required,
  `source:name`, `lang:fa|ps|en`, `category:id`, `province:id`,
  `after:YYYY-MM-DD`, `before:YYYY-MM-DD` (discovery time, not
  plausibility-clamped), `has:image`, `has:fulltext`,
  `is:breaking`, `is:featured`. Unknown keys stay plain tokens.
- Light English stemming in search alternatives (`flooding` /
  `flood`, `elections` / `election`, `cities` / `city`), still
  word-boundary matched. The simple `NewsStore::search` honours
  fuzzy/source/category/has: operators too.

### Editorial (`store.rs`, `api.rs`)
- Scheduled expiry: `expire_at_ms` on article/input/patch and
  `expireAtMs`/`clearExpireAt` in the API; a published article
  stops being public at expiry (query, `is_public_at`, cluster
  public counts). Expiry at/before publish time is refused on
  create and patch; audit action `expiry-scheduled`; editorial
  JSON carries `expireAt`.
- Duplicate warning before create: `NewsDb::editorial_duplicates`
  (same canonical URL / same normalized title / near title,
  scored, capped, self-excludable) and
  `api::editorial_duplicate_check` returning
  `{items, hasDuplicates}`.

## Tests

- Baseline: 125 unit + 2 cluster-quality + 1 live-api passing,
  2 ignored.
- After: **130 unit + 2 cluster-quality + 1 live-api passing,
  2 ignored** (+5 unit: SSRF, sitemap/discovery/typed-media,
  compound-number/events, search-operators/expiry/duplicates,
  autodiscovery pipeline).
- Labelled clustering: **49 items, 25 groups, tp=38 fp=0 fn=0,
  precision 1.000, recall 1.000, F1 1.000**; labelled dedupe
  **8/8 correct**.
- `CARGO_BUILD_JOBS=2 cargo test -p unified-news` (TMPDIR pointed
  inside the crate because the shared `/tmp` tmpfs was full;
  command otherwise unchanged).
- `scripts/english-gate.py --source`: PASS, 0 findings.
- One pre-existing warning remains (deprecated rustls
  `ring::default_provider` in `fetch.rs`), untouched by this wave.

## Live proof

`crates/news/examples/wave16_live.rs` — bounded real-network run
through the production path, exit 0, `all_ok: true`:

- BBC Persian (fa): HTTP 200, 29 seen / 29 inserted.
- BBC Pashto (ps): HTTP 200, 14 seen / 14 inserted.
- Khaama Press (en): **failed live** — `https://www.khaama.com/feed/`
  currently answers `text/html`, and the autodiscovery fallback
  found no ingestible advertised feed on that page. This is a
  real current publisher-side breakage of a bundled source
  (verified working in wave 15), reported, not hidden; the
  bundled pack was not edited in this lane.
- Re-ingest of BBC Persian: 29 seen, **0 inserted** (dedupe exact),
  store stayed 43.
- Autodiscovery against `https://www.bbc.com/persian`: HTTP 200,
  **0 advertised feeds discovered** (BBC does not advertise an
  alternate feed link there); autodiscovery itself is proven by
  the local fixture test, not by BBC.
- Search operators over the live store: `lang:fa` 29, `lang:ps`
  14, `has:image` 43, `source:bbc` 43.
- Cluster census: 43 articles, 43 clusters, 0 multi-article and
  0 multi-language clusters in this bounded fa+ps sample (the two
  BBC services carried no overlapping story in this window).
- SSRF: 14/14 wave-16 refusal shapes refused; all 7 bundled feed
  URLs pass the URL guard.

## Unproven

- Autodiscovery against a real publisher homepage that advertises
  a feed (BBC Persian advertises none; Khaama's HTML page yielded
  none) — proven only against the local fixture server.
- Khaama Press bundled feed health: currently HTML/bot-wall
  shaped; whether it recovers or needs a new URL is an operator
  decision outside this lane's scope (bundled pack untouched).
- Sitemap ingestion against a real publisher sitemap (fixture
  only); sitemap-index child fetching is not automated.
- Cross-language clustering on live fa/ps overlap (none occurred
  in the bounded sample); labelled-corpus quality is fixture
  scale (49 items), not a production evaluation.
- Windows build/run of the news section.
- Tracked ingest (`ingest_url_tracked`) does not yet use the
  autodiscovery fallback; only `ingest_url` does.
