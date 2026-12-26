# Wave 21 — Web-research tools research & clean-room implementation

Date: 2026-12-25. Lane: WEB-RESEARCH. New crate: `crates/agent-ext-web/`
(registered in workspace members). English-only product text.

## What was researched (licence-aware)

| Project | What it is | Licence | What we took |
|---|---|---|---|
| Crawl4AI (`unclecode/crawl4ai`) | Self-hostable crawler producing LLM-ready Markdown/JSON, extraction strategies, browser control | Apache-2.0 | Pattern only: page → clean Markdown + structured metadata |
| Firecrawl (`firecrawl/firecrawl`) | Web-to-Markdown/data API, whole-site crawl, sitemap scanning, JS rendering | **AGPL-3.0** (copyleft; hosted extras proprietary) | Pattern only: sitemap-first crawl planning, Markdown as agent input. **No code copied** — AGPL code must not enter this MIT/Apache workspace |
| browser-use (`browser-use/browser-use`) | Python agent driving a real browser (click/fill/navigate) | MIT | Pattern only: agent loop needs clean page state; our existing website/browser-use lane already covers driving |
| Skyvern (`Skyvern-AI/skyvern`) | Vision-first browser workflow automation | **AGPL-3.0** (anti-bot is cloud-only) | Pattern only: workflow goals over fragile selectors. **No code copied, no anti-bot anything** |

Licence sources checked 2026-12-25 via web search of GitHub-derived
listings (incube.club top-10 AI browser agents, ossalternatives.org,
xerj.org comparisons — all reporting the same licences). Conclusion:
two of the four are AGPL, so the only safe route for all four is
clean-room reimplementation of the *ideas*, which is what was done.
Nothing was copied from any project, permissive or not.

## Explicit non-goals (no bypass)

- No network code in the crate at all: callers fetch, and only after a
  robots check. No CAPTCHA/human-verification bypass, no anti-bot
  evasion, no fingerprint spoofing, no credential/cookie harvesting.
- robots.txt is honoured, including crawl-delay; disallowed URLs are
  reported as blocked for audit, never queued.

## Implemented (`crates/agent-ext-web`, pure Rust, serde/serde_json only)

- `urlnorm` — RFC 3986-subset parsing, canonicalisation (lowercase
  scheme/host, default-port/fragment removal, tracking-parameter
  stripping `utm_*`/`fbclid`/`gclid`/…, sorted query, dot-segments),
  relative-URL resolution rejecting `javascript:`/`data:`/`mailto:` etc.
- `robots` — RFC 9309-subset parser: groups, most-specific agent match,
  longest-rule wins with Allow winning ties, `*` wildcard and `$`
  anchor, `Crawl-delay`, `Sitemap:` directives.
- `sitemap` — sitemaps.org XML `urlset` + `sitemapindex` (loc, lastmod,
  changefreq, priority, entity decoding) and plain-text sitemaps.
- `html` — tolerant tokenizer; script/style/noscript/template/svg/
  iframe dropped; entity decoding incl. numeric/hex.
- `readability` — boilerplate stripping (nav/header/footer/aside/form +
  class/id hints) and text-density/link-density container scoring;
  extracts title, description, lang, author, published, heading outline,
  resolved links, word count, confidence score.
- `markdown` — HTML→Markdown: headings, paragraphs, strong/em/code,
  links (resolved, non-http dropped to text), images, nested ul/ol,
  blockquote, fenced pre, hr, tables.
- `dedupe` — clean-room SHA-256 (FIPS 180-4, known-vector tested) over
  normalised text + 64-bit SimHash over word 3-shingles for
  near-duplicate detection (Hamming threshold).
- `citation` — citation ledger: stable `[n]` ids, canonical URL, title/
  author/published, caller-supplied access time (clock-free), content
  hash, snippet, revision tracking when a URL's content changes,
  `verify()` tamper check, Markdown bibliography, JSON round-trip.
- `lib` — `plan_crawl` (seeds + sitemap → canonicalised, deduped,
  robots-filtered, priority-sorted queue + blocked list + crawl-delay)
  and `build_report` (extract → dedupe → ledger → cited Markdown report).

## Tests

18 unit tests across the modules (robots longest-match/specific-agent,
sitemap index/urlset/text, SHA-256 vectors, exact+near dedupe,
readability boilerplate rejection, Markdown constructs, ledger
dedupe/revision/verify, crawl-plan robots blocking, report pipeline).

## Integration notes / next steps

- Wire `plan_crawl` + `build_report` behind the agent's research tool in
  the orchestration/website lane; fetching must reuse the one-browser /
  polite-fetch path and pass `is_allowed` + crawl-delay first.
- JS-rendered pages still need the existing browser lane to supply HTML;
  this crate intentionally does not render.
- Future: RSS/Atom feed parsing, PDF text already covered by media lane.
