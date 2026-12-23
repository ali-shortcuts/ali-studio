# Scanner -- wave 11 parity

Mr Scanner desktop core, native Rust (`crates/scanner`). English-only
product surface. Local only, v0.1. Safety default unchanged: the
guarded audit is loopback-only unless a caller explicitly chooses a
private-network or named-host policy, port scans stay capped
(1024 ports, concurrency 32, rate limit, clamped timeouts), and all
proof in this wave is fixtures plus 127.0.0.1 servers. No third-party
host was scanned.

## Capability count

| | wave 10 | wave 11 |
|---|---|---|
| Catalog checks | 62 | **78** (+16) |
| Categories | 6 | 6 (same) |
| headers | 18 | 21 |
| tls | 18 | 22 |
| dns | 11 | 15 |
| ports | 5 | 8 |
| cookies | 6 | 8 |
| watch | 4 | 4 |

Every new check is wired through a collector, coverage accounting and
the English report; none is catalog-only. Catalog validation also got
stricter (id charset, minimum base confidence, minimum actionable
English title/remediation length).

## New checks

Headers:

- `headers.csp-incomplete-directives` -- CSP present but missing
  `base-uri` (which never falls back to `default-src`), or missing
  `object-src` with no `default-src` fallback either.
- `headers.cache-control-sensitive` -- response sets a cookie yet
  allows shared caching (`public` / `s-maxage`): a CDN or proxy may
  replay one user's response to others.
- `headers.content-type-missing` -- 2xx response (except 204) with no
  `Content-Type`. Only claimed when the status is actually known; the
  header-pairs-only path does not guess.

TLS (chain / key / usage; `CertificateInfo` now also parses SPKI key
size, EC curve OID and the ExtendedKeyUsage extension from DER):

- `tls.no-san` -- CN-only certificate, no SAN entries (browsers reject).
- `tls.weak-key` -- RSA/DSA under 2048 bits or EC under P-256, with
  severity tiered by how far below the floor the key is. Key size is
  parsed from the SPKI (RSA modulus, DSA p, EC named curve, Ed25519 /
  Ed448); unparseable key material yields no size and no finding,
  never a guessed one.
- `tls.eku-not-serverauth` -- EKU extension present without serverAuth
  (or anyEKU). Absent EKU means any usage and is not flagged.
- `tls.chain-cert-expired` -- an intermediate/root in the presented
  chain is expired or not yet valid. Previously the collector dropped
  chain `expired` / `weak_signature` issues entirely, so a valid leaf
  hid a broken path; intermediate weak signatures now also surface
  under `tls.weak-signature`.
- Expiry urgency: `tls.expiring-soon` is Medium at 30 days and High
  at 7 days or less.

DNS / email auth (pure analysis of already-fetched records, no extra
queries beyond the existing opt-in SPF/DMARC lookup):

- `dns.reserved-address` -- public hostname resolves to documentation
  TEST-NET, CGNAT, benchmarking, multicast, unspecified or 240/4
  space. Private/loopback answers stay under `dns.private-address`;
  the two never double-count, and neither fires for a loopback or
  private-network target.
- `dns.spf-lookup-limit` -- SPF needs more than 10 DNS lookups
  (RFC 7208 permerror; SPF fails open). Counts include/a/mx/ptr/
  exists/redirect, qualifiers ignored.
- `dns.dmarc-multiple` -- more than one DMARC record, which receivers
  must ignore entirely (RFC 7489). `EmailAuthAudit` now carries
  `dmarc_record_count`.
- `dns.dmarc-partial` -- enforcement with holes: `pct` below 100 or a
  subdomain policy weaker than `p`.

Ports (sensitive table also grew: TFTP, SNMP, LDAP, rsh, SOCKS,
Oracle DB, Kibana, WinRM, Consul, git daemon, Webmin):

- `ports.database-open` / `ports.remote-access-open` -- database and
  remote-access ports are routed to checks that name the actual risk
  class instead of one generic sensitive-port finding.
- `ports.banner-mismatch` -- a confidently identified banner service
  contradicts the port's usual service (SSH on 443, HTTP on 22).

Cookies:

- `cookies.samesite-invalid` -- SameSite value browsers ignore.
- `cookies.duplicate-name` -- same cookie name set repeatedly in one
  response (session-confusion source).
- Adversarial `Max-Age` values saturate instead of failing to parse,
  so `Max-Age=99999999999999999999` is correctly long-lived.

## Confidence scoring accuracy

- `confidence::compute` now counts one signal per (plugin, polarity),
  strongest class wins. Before, one plugin reporting the same STRONG
  signal twice manufactured a decisive verdict from a single
  observation; corroboration must come from independent plugins. A
  plugin that both supports and refutes still counts on both sides.
  This is a deliberate, documented deviation from mr-scanner
  ConfidenceEngineV3 summation; weights, clamp (0.05..0.95), verdict
  rules and wire names are unchanged.
- `risk_score` gives repeats of the same check diminishing returns
  (full, 1/2, 1/4, ...) so twenty identical cookie findings cannot
  outrank distinct severe defects.
- Port findings separate certainty of "open" from identity of the
  service: banner-confirmed 0.97, port-number assumption 0.90 (and the
  evidence says so), banner-contradicted 0.60 plus a mismatch finding.
- `Exposure` gained `Private` (RFC1918 / ULA / link-local / CGNAT
  literal): labelled honestly, not downgraded like loopback (LAN
  attackers can reach it), and private answers for a private target
  are not findings. Hostnames still classify public -- DNS answers are
  not trusted to prove locality.
- Non-finite confidence is treated as zero confidence everywhere
  (calibration, risk, statistics) instead of propagating NaN.
- Evidence is sanitized at finding construction: control characters
  (including newlines a banner could use to forge report lines) are
  stripped and length is capped.

## Coverage accounting and English report

- Coverage is more precise: TLS chain-structure checks are claimed
  only when a chain report was actually produced, protocol and cipher
  checks are gated separately, and all wave-11 DNS/TLS checks are in
  the per-check accounting. Headers/cookies/ports/watch roll up by
  category as before.
- `Coverage` now carries `coverage_percent` and per-category
  (covered, total) counts.
- The full report shows coverage percent, per-category coverage, how
  many covered checks produced no finding (evidence of absence,
  distinct from never-run checks), the checks not covered, confidence
  band + mean + median, and a deduplicated "Fix first" list. The
  summary and JSON export carry the same fix-first list, confidence
  median/band and catalog counts by category.

## Adversarial proof (fixtures + loopback only)

- Certificate DER truncated at every prefix length and mutated with a
  deterministic byte generator: parser errors, never panics.
- Malformed DNS packets: absurd answer counts, compression-pointer
  loops, truncated rdata -- rejected, no hang.
- Silent 127.0.0.1 server: HTTP audit and port banner grab time out
  inside their bounds and report honestly.
- Malformed banner (non-HTTP garbage) and huge header blocks: bounded
  read, honest error / capped headers.
- Evidence injection: banner text with newlines/control characters
  cannot forge report lines.
- Live harness: `tests-live/wave11-scanner/run.sh` (catalog accounting
  plus the wave11 Rust tests).
- Test count: 77 passed / 1 ignored before, 90 passed / 1 ignored
  after (13 new wave11 tests), `CARGO_BUILD_JOBS=2 cargo test -p
  unified-scanner`, no compiler warnings. The ignored test is the
  pre-existing live-network watch proof, not run by design.

## Unproven

- TLS signatures and root-store trust (chain structure, key size, EKU
  and validity are validated locally; signatures are not verified).
- Live HTTPS response headers (no TLS client stack in this crate;
  raw-response audit only), OCSP stapling/revocation, CAA and DKIM
  records (not queried), DoH answer content (reachability only).
- Real public-host behaviour: by design nothing in this wave scanned
  a third party; named-host audits remain an explicit caller choice.
- Cellular / zero-rating behaviour (Android-only in mr-scanner).
- Windows build/run of this wave (Linux proof only).
