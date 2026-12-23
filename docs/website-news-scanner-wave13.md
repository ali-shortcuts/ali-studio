# Website + news + scanner — wave 13 depth

Scope owned by this lane: `crates/website/**`, `crates/news/**`,
`crates/scanner/**`, this file, `evidence/website-news-scanner-wave13/`.
Local only, no GitHub/push, version stays `v0.1`. Product strings
English-only; Persian/Pashto remains processed data only (encoded
tables unchanged; no new raw fa/ps text added). One-browser rule
unchanged: fixture-only website proof, no browser launched, no live
login, no verification bypass, no fake accounts; login-gated sites
stay fail-closed.

## Capability counts (before -> after)

| Lane | Before (wave 12) | After (wave 13) |
| --- | --- | --- |
| Website tests | 218 passed / 1 ignored | 222 passed / 1 ignored |
| Website sites | 8 (2 reviewed guest maps, 6 candidate/fail-closed) | unchanged |
| News tests | 116 unit + 1 integration / 2 ignored | 120 unit + 1 integration / 2 ignored |
| News feed formats | RSS, Atom, RDF, JSON Feed | unchanged, hardened |
| Scanner catalog checks | 81 | 86 (+5) |
| Scanner tests | 94 passed / 1 ignored | 95 passed / 1 ignored |

Scanner checks by category: headers 23 -> 26, TLS 22, DNS 15 -> 16,
ports 8, cookies 9 -> 10, watch 4.

## Website: selector-drift resilience + session recovery

Adversarial bugs found and fixed at the root (fixtures only):

1. **Credential-selector evasion.** Selector validation only
   rejected literal `type=password` spellings, so operator forms
   (`[type*=pass]`, `[type~=password]`, `[name=password]`),
   one-time-code autocomplete, and CSS-escape spellings
   (`[type="pass\77 ord"]`) passed. Validation now CSS-unescapes
   first and rejects the credential vocabulary itself; no reviewed
   chat control needs those words. Whitespace-variant duplicate
   selectors across slots (`div .x` / `div  .x`) are now also one
   control, not two.
2. **Observation hygiene.** Control characters in an untrusted
   slot-observation name rode verbatim into health issues
   (monitor/report line forging). They are neutralized; dispatch
   still fails closed. Drift-tracker recovery is pinned end to
   end: transient fatal -> unknown poll (streak neither advances
   nor resets) -> persistent drift -> clean poll recovers to
   healthy dispatch with streaks reset.
3. **Hidden CAPTCHA frame false wall.** The page-signal reader
   counted any CAPTCHA iframe, including the hidden reCAPTCHA
   frame present on ordinary pages. Only a visible frame counts
   now (matching the wave-12 banner-scan rule). The wave-9
   structural-banner bound is re-pinned: short quota/rate error
   text gates beside a composer, long whole-panel text quoting
   the same phrase does not.
4. **Registry reconcile tab theft.** A stale site processed first
   could rebind onto another site's live remembered tab (when that
   tab had navigated to the first site's host, e.g. during
   sign-in), and the rightful owner's record was then dropped as a
   duplicate claim. Live remembered tabs are pre-claimed before
   any rebind; duplicate-claim detection is tracked separately.
5. **Registry validation bounds.** Hand-edited state with userinfo
   credentials in the persisted URL, a non-origin `origin`, a
   control/whitespace/flood target id, or a flood profile path
   now refuses instead of persisting further. `url_origin`
   normalizes scheme case so a recorded `HTTPS://` tab still
   round-trips.
6. **Quarantine safety.** `load_or_recover` quarantined any load
   error, including an unreadable-but-valid file, and a second
   corrupt file in the same second overwrote the first
   quarantine. Only content that fails parse/validation is
   quarantined, and quarantine names never overwrite.

## News: dedup/clustering quality + feed resilience

1. **Generic-title identity.** An exact title fingerprint dropped
   (same source) or clustered (other source) any same-day item
   sharing a short generic title, and short titles shared a
   cluster id by construction. Titles under 4 tokens are no
   longer story identity in the store or the simple `NewsStore`;
   their fresh cluster is keyed by URL. Exact reposts under a
   generic title are still caught by a new per-source
   content-hash dedup (title+summary, substantial summary only),
   and GUID identity is trimmed/bounded so padded GUIDs cannot
   split dedup.
2. **Clustering quality corpus.** A labeled pair corpus (wire
   rewrite, casualty-count update, same-topic different event,
   boilerplate-sharing different stories) measures precision and
   recall over `simhash::compare`: 2 true positives, 4 true
   negatives, 0 false positives/negatives on the corpus. This is
   a fixture corpus, not a claim about live publisher feeds.
3. **Feed resilience.** BOM-prefixed JSON/RSS feeds detect and
   parse; `<items>`/`<titlex>`/`<linkage>` prefix lookalikes no
   longer shadow real `<item>`/`<title>`/`<link>` elements;
   JSON Feed numeric ids keep GUID identity; a refused image
   scheme stores no empty URL; guid/author are bounded at parse
   time in both XML and JSON paths.
4. **Feed-state hardening.** Persisted conditional-GET validators
   are bounded and control-free (CRLF/flood validators are never
   stored or replayed as headers); persisted error text cannot
   forge log lines; deferred health labels are validated against
   the known set. A clean validator still survives a 304.

## Scanner: 5 new checks (81 -> 86)

Each wired through a collector, coverage accounting (headers/
cookies roll up by category; `dns.dmarc-no-reporting` added to
the email-auth coverage list), and the English report. Every
check has a false-positive guard in the wave-13 test:

- `headers.set-cookie-cleartext` — cookie set over plain HTTP
  (port 80), including on an HTTPS redirect; session-like names
  upgrade to High. Same cookie on 443 does not flag.
- `headers.cors-credentialed-wildcard-preflight` — credentialed
  CORS with wildcard Allow-Methods/Allow-Headers (browsers treat
  `*` literally with credentials). Public wildcard and explicit
  lists do not flag.
- `headers.legacy-xss-protection` — legacy XSS auditor enabled
  (`1; mode=block`). `0` and absent do not flag.
- `cookies.partitioned-without-samesite-none` — CHIPS Partitioned
  without SameSite=None (browsers reject it), complementing the
  wave-12 without-Secure check. Partitioned+Secure+None is clean.
- `dns.dmarc-no-reporting` — DMARC record without a `rua`
  reporting address. Not claimed when the record is absent
  (own check) or queries went unanswered.

Safe defaults unchanged: loopback default target policy, no
third-party host scanned, all proof is fixtures.

## Tests

`CARGO_BUILD_JOBS=1 cargo test -j1 -p unified-website -p
unified-news -p unified-scanner`: **website 222 passed /
1 ignored, news 120 unit + 1 integration passed / 2 ignored,
scanner 95 passed / 1 ignored; 0 failed.** 9 new `wave13_*`
tests (website 4, news 4, scanner 1). Evidence:
`evidence/website-news-scanner-wave13/RESULTS.md`.

## Unproven / still open

- Live website chat in an already-open browser (none launched,
  per the one-browser rule). Duck.ai HTTP 418 on this network
  and the six login-gated/unmapped sites remain detected and
  fail-closed, never bypassed. Selector drift against the real
  current DOM of any site is unproven; proof is adversarial
  fixtures against the reviewed maps.
- Real publisher feeds, live HTTPS header capture, and
  clustering quality on live fa/ps/en coverage on Ali's
  network/machine. The wave-13 corpus is English fixtures plus
  the earlier fa/ps wire fixtures.
- Scanner TLS trust/OCSP/CAA/DKIM and Windows build/run remain
  unproven, as in wave 12. No third-party host was scanned.
