# News section — wave 11 parity

Scope: `crates/news/**`, `tests-live/wave11-news/**`, this file.
Local only, v0.1. Persian/Pashto news content from external sources
stays data; product UI/API strings are English-only; new fa/ps
processing tables (number words, event lexicon, search alternatives)
are stored encoded via `unified_core::encoded_text::dw/dwords`, the
same english-gate pattern as existing tables. The windows-1256 table
is numeric codepoints.

## Capability count

Metric: public items (`pub fn/struct/enum/const`, incl. methods)
across `crates/news/src/*.rs`, counted with grep.

- Before: **293**
- After: **325** (+32, incl. the new `wire` module's 5)

## Delta

### Ingestion robustness (`fetch.rs`, new `wire.rs`)
- SSRF guard hardened against alternate IP spellings a resolver may
  accept: single-integer (`2130706433`), hex (`0x7f000001`), octal
  (`0177.0.0.1`), short forms (`127.1`); IPv4 embedded in NAT64
  `64:ff9b::/96`, 6to4 `2002::/16`, Teredo `2001::/32`, and
  v4-translated `::ffff:0:0/96` must pass the IPv4 guard; IPv6 zone
  ids, percent-in-host, URL credentials, control/backslash
  characters, and numeric-looking invalid hosts are refused.
- Overall fetch deadline (not per-read): a slow-drip server cannot
  hold a worker past `timeout`. Connect falls back across every
  resolved address instead of only the first.
- Redirect loop detection (visited set) and https->http downgrade
  refusal (`FetchOptions.allow_downgrade` opts a source back in).
- Header-injection refusal for stored validators / user-agent.
- `Accept-Encoding: gzip, deflate, identity` with an own bounded
  DEFLATE inflater (RFC 1951/1952/1950, CRC/Adler verified, output
  capped at `max_bytes` — zip bombs error, never expand).
- Charset decoding: BOM, header charset, XML/HTML declaration
  sniffing; windows-1256 / ISO-8859-6 / ISO-8859-1 / UTF-16 fa/ps
  pages decode to real text instead of replacement characters.
- Strict chunked decoding and Content-Length truncation detection
  (both retryable); LF-only header terminators tolerated.
- `Retry-After` HTTP-dates (with spaces) parse correctly.
- `domain_key` understands two-level public suffixes
  (`bbc.co.uk`, `example.com.af`) so unrelated publishers no longer
  share a breaker/rate budget.
- Circuit breaker half-open admits exactly one trial; rate limiter
  memory is bounded under host churn. Only transient (and SSRF)
  failures count toward the domain breaker — one feed's 404 no
  longer gates healthy feeds on the domain.

### Feed parsing (`lib.rs`, `normalize.rs`)
- JSON Feed 1.x support; relative item/image links resolve against
  the feed URL; guid-permalink fallback.
- `parse_feed_report` diagnostics (format, seen/skipped/truncated)
  + `detect_feed_format`; hard caps (2000 items, title/summary/body
  char caps) with truncation counted, not silent.
- Malformed tolerance: comments/DOCTYPE (entity subsets) stripped
  outside CDATA so fake items never parse; unclosed final item
  salvaged; script/style bodies removed from summaries.
- Canonical URL: trailing-dot host, dot-segment resolution,
  percent-encoding normalization, percent-encoded tracking keys.
- Dates: real calendar validation (31 Feb rejected), AFT/PKT/IRST
  and other zone names, RFC 850, `YYYY/MM/DD`, date-only, fa/ps
  digit dates, hour-only offsets.

### Search fa/ps/en (`normalize.rs`, `store.rs`)
- Query syntax: `"exact phrases"` (required), `-exclusion`, bounded
  token counts (`parse_search_query`).
- Word-boundary/prefix matching replaces substring matching
  (`cat` no longer matches `category`, `12` no longer matches
  `120`; `flood` still matches `floods`, fa suffixes still match).
- Cross-language alternatives expanded (Kandahar/Jalalabad/Mazar/
  Kunduz/Ghazni/Khost, cricket, election — encoded tables).
- Script folding: Quranic marks, high hamza, heh variants.

### Dedup / clustering accuracy (`simhash.rs`)
- Spelled-out number anchors in en/fa/ps (2..=100, encoded tables):
  word-in-one-language vs digits-in-another now bridges
  cross-language clustering.
- Event lexicon: cricket, election, airstrike, humanitarian aid.
- Token/body caps bound fingerprint cost on hostile bodies.
- Editorial dedup report now also surfaces body-SimHash merge
  candidates (`via: "body"`), not only title candidates.

### Extraction quality (`extract.rs`)
- Embedded page JSON stage (`__NEXT_DATA__`, `application/json`
  blobs; bounded search) between JSON-LD and selectors.
- Subheads (`h2`/`h3`) and blockquotes kept in document order;
  near-duplicate paragraphs (Jaccard >= 0.85) dropped.
- Relative `og:image` resolved against the final URL; non-http
  images dropped. `quality_score` for health/editorial surfaces.

### OPML (`opml.rs`)
- Case-insensitive attributes (`XMLURL`), `url`+`type=rss`
  fallback, commented outlines ignored, depth/feed/byte caps.
- Import reports SSRF-blocked feeds (`blocked`/`blockedUrls`)
  instead of hiding them; canonical dedup; top-level
  `categoryKey` round-trips; invalid XML chars stripped on export.

### Feed health (`pipeline.rs`, `api.rs`)
- Health judged by the feed's own items/newest publish time
  (previously another feed's fresh article masked a stale feed).
- Empty-feed streaks decay health; 304s cannot keep a quiet feed
  HEALTHY past its stale window (`last_newest_published_ms`).
- Gate deferrals (breaker/rate-limit) are no longer counted as
  feed failures. `FeedRunResult.warning` distinguishes
  `empty_feed` from `malformed_feed`.
- Health API: success rate, failure/deferred/empty counters,
  last item count, newest published time.

### Editorial workflow (`store.rs`, `api.rs`)
- Scheduled publishing (`publish_at_ms` / `publishAtMs` embargo;
  invisible publicly until due, query + `is_public_at` aware).
- Bounded audit history per article (create/update/review/hide/
  feature/breaking/schedule/cluster merge/split), exposed in the
  editorial JSON.
- Validation: title/body caps, http(s)-only images, short
  full-text refused instead of silently clearing.
- Store: torn final JSONL line recovers instead of bricking the
  database; appends fsync; ingest identity indexes remove the
  quadratic per-item scans.

## Tests

- Baseline: 88 unit + 1 integration passing, 2 ignored.
- After: **111 unit + 1 integration passing, 2 ignored**
  (+23 unit; new tests across fetch/wire/lib/normalize/simhash/
  extract/opml/pipeline/store).
- `CARGO_BUILD_JOBS=2 cargo test -p unified-news` (run with a
  lane-local `CARGO_TARGET_DIR` to avoid the shared-target lock
  queue; the command itself is unchanged).
- `scripts/english-gate.py --source`: PASS, 0 findings.

## Live proof

`tests-live/wave11-news/run.sh` — in-process adversarial fixture
feed server driving tracked ingest: fa RSS (relative links), JSON
Feed, gzip, flaky 503+Retry-After, empty, malformed, redirect loop,
huge payload, truncated body, SSRF spellings, OPML blocked import +
round-trip, phrase/exclusion search, editorial embargo + audit,
plus a labeled fa/ps/en clustering corpus reporting
precision/recall. Prints one JSON evidence object.
Result: **31/31 checks passed**; corpus (10 labeled pairs: 4 same,
6 different) **precision 1.0, recall 1.0**. The corpus exposed one
real gap — heavily rewritten fa wire copy keeps content words
(unigram containment 0.90) while breaking 3-shingles (Jaccard
0.21) — fixed with a token-containment confirmation path in the
same-story gate (token containment >= 0.60 plus Jaccard >= 0.15;
different-story pairs measured <= 0.24 token containment).

## Unproven

- Real publisher feeds over the public internet (sandbox egress is
  fake-IP; SSRF guard rightly refuses it) — https live fetch and
  real-world charset/gzip behaviour remain to be proven on Ali's
  network/machine.
- Windows build/run of the news section.
- Clustering corpus is a small labeled fixture set (10 pairs), not
  a production-scale evaluation; the new token-containment gate
  path is calibrated on that corpus plus the wave-10 fixtures.
- Brotli content-encoding is refused (not decoded); servers that
  insist on it despite `Accept-Encoding` will fail that feed.
- Scheduled articles become visible by time check at query; there
  is no push/notification fan-out on embargo lift.
