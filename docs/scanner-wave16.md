# Scanner wave 16 (lane G)

Local only, v0.1. No GitHub work. Scope: `crates/scanner/**` plus this
document. English only.

## What changed

Catalog grows from 86 to 99 checks (+13). Every new check is wired
into the production collectors, has a labelled fixture positive and
negative, and a live localhost bad-vs-hardened case (the hardened
HTTP/DNS/TLS cases label every header/cookie/email check absent, so a
false positive on the hardened side fails the matrix).

New checks:

| Check | Collector | Live bad case | Hardened negative |
|---|---|---|---|
| `headers.basic-auth-cleartext` | `findings_from_http` (plain-HTTP audit only) | live HTTP 401 Basic challenge | hardened server; Digest challenge unit test; raw-capture path never flags (HTTPS-safe) |
| `headers.duplicate-content-length` | extra header pairs | live duplicate/conflicting Content-Length | single CL; identical combined `2, 2` unit test |
| `headers.te-and-content-length` | extra header pairs | live Transfer-Encoding + Content-Length | no TE; `identity` TE unit test |
| `headers.csp-form-action-missing` | extra header pairs | live CSP without form-action | hardened CSP with `form-action 'self'` |
| `headers.csp-report-cleartext` | extra header pairs | live `report-uri http://...` | hardened `report-uri https://...` |
| `headers.cors-allow-private-network` | extra header pairs | live `Allow-Private-Network: true` | absent; explicit `false` unit test |
| `headers.allow-trace-method` | extra header pairs | live `Allow: GET, HEAD, TRACE` | hardened `Allow: GET, HEAD` |
| `cookies.domain-attribute` | cookie collector | live bad-cookie set (`Domain=` cookie) | host-only hardened cookie; `__Host-` owned by prefix check, not double-reported |
| `dns.spf-broad-sender` | email-auth collector | live UDP TXT `ip4:0.0.0.0/0` | live good SPF `/24`; `-ip4:.../0` deny unit test |
| `dns.dmarc-policy-invalid` | email-auth collector | live UDP TXT `p=block` | live good `p=reject` |
| `dns.dmarc-invalid-reporting` | email-auth collector | live UDP TXT `rua=https://...` | live good `rua=mailto:...`; `!10m` size suffix unit test |
| `tls.key-usage-not-server` | TLS collector + DER KeyUsage bits 0/2 | openssl `s_server` leaf with `keyUsage=keyCertSign,cRLSign` only (wave16 harness) | good-chain leaf; either-bit/absent unit tests |
| `ports.cleartext-protocol-open` | port collector | real bound POP3 port 110 on loopback (FTP 21 in fixture) | closed ports; IMAPS 993 unit test |

Deepening / false-positive fixes in existing checks:

- SPF/DMARC version tokens must end at whitespace/`;`: `v=spf10` and
  `v=DMARC10` records are no longer mistaken for SPF/DMARC (they now
  correctly read as missing instead of suppressing the finding).
- DMARC invalid `p=` no longer also reports `dns.dmarc-partial`.
- Permissions-Policy wildcard parsing now catches `camera = *` and
  `camera=(self *)` forms; quoted origins and non-sensitive features
  stay clean.
- Sensitive-port table adds POP3 110, IMAP 143, HTTP proxy 3128 and
  Kubernetes kubelet 10250.
- `CertificateInfo` gains `key_usage_digital_signature` and
  `key_usage_key_encipherment` (serde-defaulted, skip-serializing
  when absent), parsed from the KeyUsage BIT STRING.

Safe defaults kept: absence is never claimed from a failed query,
advertised TRACE is Medium at 0.7 confidence (advertisement is not
proof), cookie Domain is Info (session-like names upgrade one step),
Basic-auth is only judged on the plain-HTTP collector so
Basic-over-HTTPS captures are never flagged, and no new network
traffic is generated beyond the existing bounded probes (the live
cases bind loopback servers and query a loopback fake resolver only).

## Proof

- `cargo test -p unified-scanner` (CARGO_BUILD_JOBS=2, TMPDIR and
  target dir redirected inside `crates/scanner/` because the shared
  `/tmp` tmpfs was full and the shared target lock was saturated by
  parallel lanes): 101 passed, 0 failed, 1 ignored (pre-existing
  live-network watch proof). Baseline before this lane: 98 passed.
- Live matrix harness (`examples/wave16_live_matrix.rs`, openssl
  `s_server` TLS cases appended to `run_live_cases`), run against
  loopback only: `catalog=99 fixture_cases=37 live_cases=49`,
  fixture TP=106 TN=197 FP=0 FN=0, live TP=104 TN=185 FP=0 FN=0,
  false-positive rate 0.0 on both corpora.
- Live-proven checks: 96 of 99 (wave 15: 83 of 86), 0 live-partial,
  3 live-negative-only, 0 fixture-only, 0 unproven. All 13 new
  checks are live-proven.

Honest limits: the 3 live-negative-only checks are
`tls.weak-cipher` (RC4/DES/NULL ciphers are compiled out of this
openssl), `headers.other` (unknown-header routing has no live
trigger) and `ports.filtered-ambiguous` (in this run the
documentation address 192.0.2.1 answered as Open in this
environment, so no filtered state could be labelled live; the
harness notes this instead of claiming it). TLS signatures/root
trust are not verified, and live HTTPS header fetching is
unavailable in this crate.
