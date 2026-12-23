# Website + news + scanner — wave 12 parity

Scope owned by this lane: `crates/website/**`, `crates/news/**`,
`crates/scanner/**`, this file. Local only, no GitHub, version
stays `v0.1`. UI/product strings English-only; Persian/Pashto news
content remains external data only. One-browser rule unchanged:
one already-open browser, one tab per site, session preserved,
never a second browser, no verification bypass, no fake accounts;
login-gated sites stay fail-closed. No live browser was used in
this wave; website proof is adversarial fixtures, news/scanner
proof is fixtures plus loopback servers.

## Website (212 -> 218 tests)

Adversarial bugs found and fixed at the root:

1. **Gate negation cleared every gate.** Any "not required"
   phrase judged the whole banner Clear, so "No captcha required.
   Please sign in to continue" could be typed at a login wall.
   Negations now suppress only their own gate; an explicit
   "solve the captcha" instruction outranks a contradictory
   "no captcha" claim; "not signed out" / "quota not exceeded"
   are clear states.
2. **Gate evasion spellings.** Zero-width/format/tag characters
   are stripped and fullwidth lookalikes fold to ASCII in banner
   normalization ("hu<ZWSP>man", fullwidth "sign in" now gate),
   matching the model-name spoofing fold.
3. **Whole-panel evidence.** `classify_gate_banner` /
   `classify_quota_banner` now refuse containers that contain
   the composer for every gate kind (they can quote our own
   typed prompt), not only in the lib banner path.
4. **Banner scan parity.** The JS scan never gathered
   session-expired, signed-out, please-sign-in, terms,
   usage/daily-limit, credits-exhausted, checking-your-browser,
   are-you-a-robot or human-verification banners, so those
   classifier gates failed open. Phrases added; action labels
   match by containment ("Please sign in"); disabled actions no
   longer count; a CAPTCHA frame must be visible (a hidden
   iframe is not a wall).
5. **Companion endpoint smuggling + privacy.** Duplicate
   Host/Origin/token/Content-Length headers, obs-fold lines,
   malformed header lines, chunked transfer-encoding and
   non-HTTP/1.x request lines refuse closed; one overall read
   deadline replaces the per-read timeout a slow-drip client
   could reset forever; command queue is bounded. Report
   signals from a non-site page (e.g. a bank tab) are dropped
   whole instead of storing URL + visible text; tab/signal
   titles and error text are capped; URL sanitization strips
   userinfo credentials everywhere (companion, network
   evidence).
6. **Network evidence.** Own-POST matching is exact-origin
   (`duck.ai.evil.com` no longer counts as the site's POST),
   and refusal evidence (418/429/403) cannot be crowded out of
   the 64-entry cap by earlier telemetry failures.
7. **Cookie import.** Non-Secure cookies refuse (all sites are
   https-only; the cookie would leak over plain HTTP);
   already-expired cookies refuse (importing one silently
   deletes the live session cookie of that name); expiries over
   the 400-day browser cap refuse; session-cookie export
   spelling (`expires: -1`) imports as a session cookie instead
   of failing the batch; import documents over 4 MiB refuse
   before parsing.

## News (111 unit + 1 integration -> 116 unit + 1 integration)

1. **Canonical URL identity.** Percent-encoded dot segments
   (`%2e%2e`, `.%2e`) now resolve like literal ones instead of
   producing a literal `/../` identity dedup could not match.
   Google News wrapper unwrapping is exact-host and bounded to
   3 iterations (before: any host containing `news.google.com`
   unwrapped, and nested wrappers recursed without bound — a
   crafted feed link could stack-overflow). IPv6 authority junk
   (`[::1]evil`, `[::1]:abc`) and percent/punctuation hosts
   refuse. `resolve_url` never returns `javascript:`/`data:` or
   backslash host-confusion references as stored links.
2. **RSS correctness.** `<pubDate>` is RFC 822 (was RFC 3339,
   which strict readers reject), `<guid isPermaLink="false">`,
   and XML-1.0-forbidden control characters are stripped so one
   bad feed title cannot make the whole document unparseable.
3. **Trending embargo.** Judged at the caller's `now_ms`, not
   the wall clock, so a scheduled story cannot leak early.
4. **Search exclusion.** Excluded terms veto in full text and
   facets too, not only title/summary. Cursors are length- and
   shape-bounded before decoding.
5. **Push surface bounds.** Token length, app-version/language
   length, topics per registration (32) and registry size are
   bounded; corrupt registry JSON (duplicate ids, unknown
   platform) fails closed and topics re-sanitize on load;
   `audience()` normalizes case like stored topics; FCM topic
   is sanitized to the registered form (`province-Kabul` meets
   `province-kabul`) and title/body are capped so one bad
   article cannot make FCM reject its own notification.

Clustering precision/recall from wave 11 is unchanged (no
clustering code touched this wave; the labeled corpus result
carries over, not re-claimed as new).

## Scanner (78 -> 81 catalog checks; 90 -> 94 tests)

New checks, each wired through a collector, coverage accounting
(headers/cookies category roll-up) and the English report:

- `headers.vary-origin-missing` — origin-specific
  `Access-Control-Allow-Origin` without `Vary: Origin` (shared
  cache can replay one origin's CORS grant to another).
- `headers.hsts-preload-ineligible` — `preload` token without
  max-age >= 31536000 + includeSubDomains.
- `cookies.partitioned-without-secure` — CHIPS Partitioned
  cookie browsers reject.

Accuracy fixes to existing checks (false positives/negatives):

- **Interim responses:** 100/103 blocks are skipped everywhere
  (header audit, cookies, sanitized headers, extra checks, live
  read loop); before, a 103 was graded as the final response
  and the real headers were missed. Status codes must be
  exactly three digits (`HTTP/1.1 2000` is not a status). A
  bare header block keeps its first header.
- **CSP directive-aware:** `frame-ancestors *` is clickjacking,
  not protection; the word inside a report-uri path is not a
  directive; `'unsafe-inline'` counts only in script directives
  and is inert when a nonce/hash source is present; scheme-wide
  script sources (`https:`, `data:`, `blob:`) flag like `*`;
  wildcard `base-uri`/`object-src` is not hardening.
- **Value-aware headers:** Referrer-Policy uses the last
  recognized fallback token (unrecognized = no policy); COOP
  `unsafe-none` and COEP `unsafe-none` / CORP `cross-origin`
  isolate nothing; Permissions-Policy wildcard sensitive
  features flag; HSTS includeSubDomains is token-parsed;
  duplicate-header detection covers COOP/COEP/CORP/CORS/
  Cache-Control/Permissions-Policy too.
- **Cache-Control:** `no-store`/`private` override `public`,
  and `s-maxage=0` is not shared-cacheable (was a false
  sensitive-cache finding).
- **Cookies:** attribute shapes browsers accept now parse
  (`SameSite = Strict`, `Secure=true`, `SameSite="Lax"`);
  far-future `Expires=` counts toward the long-lived check
  (previously only Max-Age was seen).
- **Live HTTP audit:** one overall deadline (slow-drip cannot
  reset it), connect fallback across all resolved addresses,
  valid IPv6 Host header, control/space hosts refused before
  the request line, and a small complete final response returns
  promptly instead of waiting out the timeout on keep-alive.

## Tests

`CARGO_BUILD_JOBS=1 cargo test -p unified-website -p
unified-news -p unified-scanner` (lane-local target dir outside
`/tmp`, which is a 512 MiB tmpfs here): **website 218 passed /
1 ignored, news 116 unit + 1 integration passed / 2 ignored,
scanner 94 passed / 1 ignored; 0 failed.** 15 new `wave12_*`
regression tests (website 6, news 5, scanner 4). Only warning
is the pre-existing rustls `default_provider` deprecation in
`crates/news/src/fetch.rs` (untouched this wave).

## Unproven / still open

- Live website chat in an already-open browser (no CDP browser
  was reachable; none was launched, per the one-browser rule).
  Duck.ai HTTP 418 on this network and the six login-gated /
  unmapped sites remain as wave 11 left them: detected,
  fail-closed, never bypassed.
- Real publisher feeds and live HTTPS header capture on Ali's
  network/machine; clustering corpus remains the wave-11
  labeled fixture set.
- Scanner TLS trust/OCSP/CAA/DKIM and Windows build/run remain
  unproven, as in wave 11. No third-party host was scanned.
